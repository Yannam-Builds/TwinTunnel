package app.twintunnel

/** The Rust engine (android/jni). Every call blocks: use it off the main thread. */
object Native {
    init {
        System.loadLibrary("ttjni")
    }

    /** Starts the engine once per process. Null when it runs, else why it couldn't start. */
    @JvmStatic external fun start(dataDir: String, logDir: String): String?

    /** One engine command (the same set the desktop app uses). Answers {"ok":…,"value"|"error":…}. */
    @JvmStatic external fun call(cmd: String, args: String): String

    /** The networks the phone has open, as JSON (name, kind, handle, ipv4, iface). */
    @JvmStatic external fun setNetworks(json: String)

    /** Whole-phone mode: the VPN's descriptor, or -1 to stop. `forget` keeps the setting on. */
    @JvmStatic external fun vpn(fd: Int, forget: Boolean): String?

    /** Writes the download list to disk. */
    @JvmStatic external fun save()
}
