// Fake "VPN provider": two WireGuard peers each with own netstack, HTTP server inside + UDP echo.
package main
import (
  "sync/atomic";"strconv";"bytes";"time";"crypto/rand";mrand "math/rand";"encoding/binary";"encoding/base64";"encoding/hex";"fmt";"net";"net/http";"net/netip";"os";"io"
 "golang.org/x/crypto/curve25519"
 "golang.zx2c4.com/wireguard/conn";"golang.zx2c4.com/wireguard/device";"golang.zx2c4.com/wireguard/tun/netstack")
func kp()([]byte,[]byte){p:=make([]byte,32);rand.Read(p);p[0]&=248;p[31]=(p[31]&127)|64;pub,_:=curve25519.X25519(p,curve25519.Basepoint);return p,pub}
var blob, other []byte
var busy int32
func init(){ r:=mrand.New(mrand.NewSource(42)); blob=make([]byte,64<<20); r.Read(blob); r2:=mrand.New(mrand.NewSource(43)); other=make([]byte,64<<20); r2.Read(other) }
// slowWriter caps one response to about rate bytes per second
// huge: 1 GiB that repeats the 64 MiB blob, served with ranges, for benchmarks
type huge struct{}
func (huge) ReadAt(p []byte, off int64)(int,error){ n:=0; for n<len(p) && off+int64(n) < 1<<30 { i:=(off+int64(n))%int64(len(blob)); n+=copy(p[n:], blob[i:]) }; if n==0 {return 0,io.EOF}; return n,nil }
type slowWriter struct{ http.ResponseWriter; rate int }
func (s slowWriter) Write(b []byte)(int,error){ n:=0; for len(b)>0{ k:=len(b); if k>16384{k=16384}; m,err:=s.ResponseWriter.Write(b[:k]); n+=m; if err!=nil{return n,err}; b=b[k:]; time.Sleep(time.Duration(k)*time.Second/time.Duration(s.rate)) }; return n,nil }
func main(){
 for i,port:=range []int{51820,51821}{
  sp,spub:=kp(); cp,cpub:=kp()
  srvIP:=netip.MustParseAddr(fmt.Sprintf("10.9.%d.1",i)); cliIP:=fmt.Sprintf("10.9.%d.2",i)
  t,tn,_:=netstack.CreateNetTUN([]netip.Addr{srvIP,netip.MustParseAddr("10.9.9.9")},nil,1420)
  d:=device.NewDevice(t,conn.NewDefaultBind(),device.NewLogger(device.LogLevelError,""))
  d.IpcSet(fmt.Sprintf("private_key=%s\nlisten_port=%d\npublic_key=%s\nallowed_ip=%s/32\n",hex.EncodeToString(sp),port,hex.EncodeToString(cpub),cliIP))
  d.Up()
  ln,_:=tn.ListenTCP(&net.TCPAddr{Port:80}); name:=fmt.Sprintf("tunnel%d",i)
  go http.Serve(ln,http.HandlerFunc(func(w http.ResponseWriter,r *http.Request){
    if r.URL.Path=="/huge.bin"{w.Header().Set("ETag",`"huge-v1"`);http.ServeContent(w,r,"huge.bin",time.Time{},io.NewSectionReader(huge{},0,1<<30));return}
    if r.URL.Path=="/big"{io.CopyN(w,rand.Reader,200<<20);return}
    // speed-test endpoints shaped like speed.cloudflare.com's
    if r.URL.Path=="/__down"{n,_:=strconv.ParseInt(r.URL.Query().Get("bytes"),10,64);io.CopyN(w,rand.Reader,n);return}
    if r.URL.Path=="/__up"{io.Copy(io.Discard,r.Body);return}
    if r.URL.Path=="/file.bin"{w.Header().Set("Content-Disposition",`attachment; filename="test file.bin"`);http.ServeContent(w,r,"file.bin",time.Unix(0,0),bytes.NewReader(blob));return}
    // (signed.bin and notag.bin are slow through tunnel1, so tests can catch them mid-way)
    // a signed link: "?token=expired", or "exp<unix seconds>" in the past, is refused; the file
    // carries a strong ETag
    if r.URL.Path=="/signed.bin"{tok:=r.URL.Query().Get("token");if tok=="expired"{w.WriteHeader(403);return};if len(tok)>3&&tok[:3]=="exp"{t,_:=strconv.ParseInt(tok[3:],10,64);if time.Now().Unix()>t{w.WriteHeader(403);return}};if name=="tunnel1"{w=slowWriter{w,2<<20}};w.Header().Set("ETag",`"blob-v1"`);http.ServeContent(w,r,"signed.bin",time.Time{},bytes.NewReader(blob));return}
    // the same size as signed.bin but other bytes, with its own ETag
    if r.URL.Path=="/other.bin"{w.Header().Set("ETag",`"other-v1"`);http.ServeContent(w,r,"other.bin",time.Time{},bytes.NewReader(other));return}
    // the same bytes as signed.bin, with nothing to prove it
    if r.URL.Path=="/notag.bin"{if name=="tunnel1"{w=slowWriter{w,2<<20}};http.ServeContent(w,r,"notag.bin",time.Time{},bytes.NewReader(blob));return}
    // tunnel1 is slow here (about 2 MB/s per request); tunnel0 is fast
    if r.URL.Path=="/shaped.bin"{if name=="tunnel1"{w=slowWriter{w,2<<20}};w.Header().Set("ETag",`"blob-v1"`);http.ServeContent(w,r,"shaped.bin",time.Time{},bytes.NewReader(blob));return}
    // at most 3 requests at a time over both tunnels; more get 503
    if r.URL.Path=="/busy.bin"{if atomic.AddInt32(&busy,1)>3{atomic.AddInt32(&busy,-1);w.WriteHeader(503);return};defer atomic.AddInt32(&busy,-1);w=slowWriter{w,4<<20};http.ServeContent(w,r,"busy.bin",time.Time{},bytes.NewReader(blob));return}
    if r.URL.Path=="/norange.bin"{w.Header().Set("Content-Length","4194304");w.Write(blob[:4<<20]);return}; fmt.Fprintf(w,"hello via %s from %s",name,r.RemoteAddr)}))
  // torrent test rig: UDP tracker + forward to the host's seeder on 127.0.0.1:16881
  tr,_:=tn.ListenUDPAddrPort(netip.AddrPortFrom(netip.MustParseAddr("10.9.9.9"),6969))
  go func(){b:=make([]byte,2000);for{n,a,err:=tr.ReadFrom(b);if err!=nil{return};if n<16{continue}
    act:=binary.BigEndian.Uint32(b[8:12]);tx:=b[12:16]
    if act==0{r:=make([]byte,16);copy(r[4:8],tx);binary.BigEndian.PutUint64(r[8:],0x1234);tr.WriteTo(r,a);continue}
    // DEAD_PEERS=n adds n peers that never answer (half: SYNs vanish) or refuse at once (half:
    // closed ports on 10.9.9.9), like the many stale addresses in a real swarm. UDP replies are
    // capped near 1400 bytes, so they're spread over announces at random.
    if act==1&&n>=98{dead,_:=strconv.Atoi(os.Getenv("DEAD_PEERS"));k:=dead;if k>200{k=200};r:=make([]byte,20+6*(8+k));binary.BigEndian.PutUint32(r[0:],1);copy(r[4:8],b[12:16]);binary.BigEndian.PutUint32(r[8:],30);binary.BigEndian.PutUint32(r[16:],uint32(8+k));for i:=0;i<8;i++{copy(r[20+6*i:],[]byte{10,9,9,9});binary.BigEndian.PutUint16(r[24+6*i:],uint16(6881+i))};for j:=0;j<k;j++{o:=20+6*(8+j);x:=mrand.Intn(dead);if x%2==0{copy(r[o:],[]byte{10,77,byte(x>>8),byte(x)});binary.BigEndian.PutUint16(r[o+4:],6881)}else{copy(r[o:],[]byte{10,9,9,9});binary.BigEndian.PutUint16(r[o+4:],uint16(20000+x))}};tr.WriteTo(r,a)}}}()
  // eight peers: 10.9.9.9:6881-6888 forward to the host's seeders on 127.0.0.1:16881-16888
  for i:=0;i<8;i++{ fl,_:=tn.ListenTCP(&net.TCPAddr{IP:net.IPv4(10,9,9,9),Port:6881+i}); host:=fmt.Sprintf("127.0.0.1:%d",16881+i)
  go func(){for{c,err:=fl.Accept();if err!=nil{return};go func(c net.Conn){h,err:=net.Dial("tcp",host);if err!=nil{c.Close();return};go func(){io.Copy(h,c);h.Close()}();io.Copy(c,h);c.Close()}(c)}}() }
  // DNS on 10.9.9.9:53: every name is 10.9.9.9 (A), nothing else; lets tests use host names
  dn,_:=tn.ListenUDPAddrPort(netip.AddrPortFrom(netip.MustParseAddr("10.9.9.9"),53))
  go func(){b:=make([]byte,1500);for{n,a,err:=dn.ReadFrom(b);if err!=nil{return};if n<17{continue}
    q:=12;for q<n&&b[q]!=0{q+=int(b[q])+1};q+=5;if q>n{continue}
    qtype:=binary.BigEndian.Uint16(b[q-4:q-2])
    r:=append([]byte{},b[:q]...);r[2]=0x81;r[3]=0x80;binary.BigEndian.PutUint16(r[6:],0);binary.BigEndian.PutUint16(r[8:],0);binary.BigEndian.PutUint16(r[10:],0)
    if qtype==1{binary.BigEndian.PutUint16(r[6:],1);r=append(r,0xc0,0x0c,0,1,0,1,0,0,0,60,0,4,10,9,9,9)}
    dn.WriteTo(r,a)}}()
  for _,ip:=range []netip.Addr{srvIP,netip.MustParseAddr("10.9.9.9")}{
  uc,_:=tn.ListenUDPAddrPort(netip.AddrPortFrom(ip,53000))
  go func(){b:=make([]byte,2000);for{n,a,err:=uc.ReadFrom(b);if err!=nil{return};uc.WriteTo(append([]byte("echo-"+name+":"),b[:n]...),a)}}()
  }
  os.WriteFile(fmt.Sprintf("wg%d.conf",i),[]byte(fmt.Sprintf("[Interface]\nPrivateKey = %s\nAddress = %s/32\nDNS = 10.9.9.9\nMTU = 1280\n\n[Peer]\nPublicKey = %s\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = 127.0.0.1:%d\n",
   base64.StdEncoding.EncodeToString(cp),cliIP,base64.StdEncoding.EncodeToString(spub),port)),0600)
 }
 fmt.Println("ready"); select{}
}
