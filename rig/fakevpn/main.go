// Fake "VPN provider": two WireGuard peers each with own netstack, HTTP server inside + UDP echo.
package main
import (
  "strconv";"bytes";"time";"crypto/rand";mrand "math/rand";"encoding/binary";"encoding/base64";"encoding/hex";"fmt";"net";"net/http";"net/netip";"os";"io"
 "golang.org/x/crypto/curve25519"
 "golang.zx2c4.com/wireguard/conn";"golang.zx2c4.com/wireguard/device";"golang.zx2c4.com/wireguard/tun/netstack")
func kp()([]byte,[]byte){p:=make([]byte,32);rand.Read(p);p[0]&=248;p[31]=(p[31]&127)|64;pub,_:=curve25519.X25519(p,curve25519.Basepoint);return p,pub}
var blob []byte
func init(){ r:=mrand.New(mrand.NewSource(42)); blob=make([]byte,64<<20); r.Read(blob) }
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
    if r.URL.Path=="/big"{io.CopyN(w,rand.Reader,200<<20);return}
    // speed-test endpoints shaped like speed.cloudflare.com's
    if r.URL.Path=="/__down"{n,_:=strconv.ParseInt(r.URL.Query().Get("bytes"),10,64);io.CopyN(w,rand.Reader,n);return}
    if r.URL.Path=="/__up"{io.Copy(io.Discard,r.Body);return}
    if r.URL.Path=="/file.bin"{w.Header().Set("Content-Disposition",`attachment; filename="test file.bin"`);http.ServeContent(w,r,"file.bin",time.Unix(0,0),bytes.NewReader(blob));return}
    if r.URL.Path=="/norange.bin"{w.Header().Set("Content-Length","4194304");w.Write(blob[:4<<20]);return}; fmt.Fprintf(w,"hello via %s from %s",name,r.RemoteAddr)}))
  // torrent test rig: UDP tracker + forward to the host's seeder on 127.0.0.1:16881
  tr,_:=tn.ListenUDPAddrPort(netip.AddrPortFrom(netip.MustParseAddr("10.9.9.9"),6969))
  go func(){b:=make([]byte,2000);for{n,a,err:=tr.ReadFrom(b);if err!=nil{return};if n<16{continue}
    act:=binary.BigEndian.Uint32(b[8:12]);tx:=b[12:16]
    if act==0{r:=make([]byte,16);copy(r[4:8],tx);binary.BigEndian.PutUint64(r[8:],0x1234);tr.WriteTo(r,a);continue}
    if act==1&&n>=98{r:=make([]byte,26);binary.BigEndian.PutUint32(r[0:],1);copy(r[4:8],b[12:16]);binary.BigEndian.PutUint32(r[8:],900);binary.BigEndian.PutUint32(r[16:],1);copy(r[20:24],[]byte{10,9,9,9});binary.BigEndian.PutUint16(r[24:],6881);tr.WriteTo(r,a)}}}()
  fl,_:=tn.ListenTCP(&net.TCPAddr{IP:net.IPv4(10,9,9,9),Port:6881})
  go func(){for{c,err:=fl.Accept();if err!=nil{return};go func(c net.Conn){h,err:=net.Dial("tcp","127.0.0.1:16881");if err!=nil{c.Close();return};go func(){io.Copy(h,c);h.Close()}();io.Copy(c,h);c.Close()}(c)}}()
  for _,ip:=range []netip.Addr{srvIP,netip.MustParseAddr("10.9.9.9")}{
  uc,_:=tn.ListenUDPAddrPort(netip.AddrPortFrom(ip,53000))
  go func(){b:=make([]byte,2000);for{n,a,err:=uc.ReadFrom(b);if err!=nil{return};uc.WriteTo(append([]byte("echo-"+name+":"),b[:n]...),a)}}()
  }
  os.WriteFile(fmt.Sprintf("wg%d.conf",i),[]byte(fmt.Sprintf("[Interface]\nPrivateKey = %s\nAddress = %s/32\nDNS = 1.1.1.1\nMTU = 1280\n\n[Peer]\nPublicKey = %s\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = 127.0.0.1:%d\n",
   base64.StdEncoding.EncodeToString(cp),cliIP,base64.StdEncoding.EncodeToString(spub),port)),0600)
 }
 fmt.Println("ready"); select{}
}
