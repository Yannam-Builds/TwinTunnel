package app.twintunnel.ui

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Uri
import android.net.VpnService
import android.os.Build
import android.os.PowerManager
import android.provider.Settings as AndroidSettings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import app.twintunnel.Engine
import app.twintunnel.Prefs
import app.twintunnel.R
import app.twintunnel.TunnelVpn

/**
 * The phone settings that decide whether TwinTunnel can do its job. Each one is checked live and
 * comes with the button that fixes it. Used by the first-run wizard and by Settings.
 */
enum class Check(val title: String, val why: String, val icon: Int, val optional: Boolean = false) {
    Notifications(
        "Allow notifications", "Android only lets an app keep downloading in the background while it shows a notification. It also shows your speed.",
        R.drawable.ic_scroll_text,
    ),
    Battery(
        "Let it run unrestricted", "Otherwise Android pauses TwinTunnel a few minutes after the screen goes off, and long downloads stop.",
        R.drawable.ic_battery_charging,
    ),
    BackgroundData(
        "Allow mobile data in the background", "Data saver blocks mobile data for apps you aren't looking at. TwinTunnel needs it to use mobile data beside Wi-Fi.",
        R.drawable.ic_smartphone,
    ),
    Networks(
        "Add Wi-Fi and mobile data", "Each gets its own free Cloudflare WARP tunnel. Two networks is what makes downloads faster.",
        R.drawable.ic_network,
    ),
    WholePhone(
        "Allow TwinTunnel as a VPN", "Only needed for whole-phone mode, which sends every app's traffic through your networks. Android asks once.",
        R.drawable.ic_shield_check, optional = true,
    ),
    AlwaysOn(
        "Always-on VPN", "In Android's VPN settings, turn on Always-on for TwinTunnel and \"Block connections without VPN\": whole-phone mode then starts by itself and nothing leaks if it stops.",
        R.drawable.ic_power, optional = true,
    ),
}

fun Check.done(ctx: Context, s: State?): Boolean = when (this) {
    Check.Notifications -> Build.VERSION.SDK_INT < 33 || ctx.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
    Check.Battery -> ctx.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(ctx.packageName)
    Check.BackgroundData -> ctx.getSystemService(ConnectivityManager::class.java).restrictBackgroundStatus != ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED
    Check.Networks -> (s?.links?.size ?: 0) >= 2
    Check.WholePhone -> VpnService.prepare(ctx) == null
    // Android doesn't tell an app whether it is the always-on VPN; this only says whether it can be.
    Check.AlwaysOn -> false
}

/** Runs the fix for one check; `onDone` re-reads the statuses when the user comes back. */
@SuppressLint("BatteryLife")
@Composable
fun rememberFixer(store: Store, onDone: () -> Unit): (Check) -> Unit {
    val ctx = LocalContext.current
    val back = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { onDone() }
    val notify = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        // asked twice and refused, Android stops asking: send the user to the app's settings
        if (!ok && Build.VERSION.SDK_INT >= 33) back.launch(Intent(AndroidSettings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(AndroidSettings.EXTRA_APP_PACKAGE, ctx.packageName))
        onDone()
    }
    val vpn = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        if (it.resultCode != Activity.RESULT_OK) store.toasts.error("Android needs your OK before whole-phone mode can work")
        onDone()
    }
    return { c ->
        val pkg = Uri.parse("package:${ctx.packageName}")
        when (c) {
            Check.Notifications -> if (Build.VERSION.SDK_INT >= 33) notify.launch(Manifest.permission.POST_NOTIFICATIONS)
            Check.Battery -> back.launch(Intent(AndroidSettings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, pkg))
            Check.BackgroundData -> back.launch(Intent(AndroidSettings.ACTION_IGNORE_BACKGROUND_DATA_RESTRICTIONS_SETTINGS, pkg))
            Check.Networks -> addBoth(store, onDone)
            Check.WholePhone -> VpnService.prepare(ctx)?.let { vpn.launch(it) } ?: onDone()
            Check.AlwaysOn -> back.launch(Intent(AndroidSettings.ACTION_VPN_SETTINGS))
        }
    }
}

/** Wi-Fi and mobile data, each with its own new WARP account (only those not added yet). */
private fun addBoth(store: Store, onDone: () -> Unit) {
    val s = store.s ?: return
    val todo = s.adapters.filter { !it.used }
    if (todo.isEmpty()) {
        store.toasts.error(if (s.adapters.isEmpty()) "Turn on Wi-Fi and mobile data first" else "Every connection already has a network")
        return
    }
    store.launch {
        for (a in todo) {
            runCatching { Engine.call("warp_network", args("name" to a.name, "adapter" to a.name)) }
                .onSuccess { store.toasts.ok("Added ${a.name} with a free WARP tunnel") }
                .onFailure { store.toasts.error("${a.name}: ${it.message}") }
        }
        store.refresh()
        onDone()
    }
}

@Composable
fun CheckRow(c: Check, done: Boolean, fix: (Check) -> Unit, busy: Boolean = false) {
    Row(Modifier.fillMaxWidth().padding(vertical = 10.dp), verticalAlignment = Alignment.Top) {
        Box(
            Modifier.padding(top = 2.dp).size(28.dp).clip(RoundedCornerShape(14.dp)).background(if (done) C.ok.copy(alpha = 0.12f) else androidx.compose.ui.graphics.Color.White.copy(alpha = 0.05f)),
            contentAlignment = Alignment.Center,
        ) { Ico(if (done) R.drawable.ic_check else c.icon, if (done) C.ok else C.muted, 15.dp) }
        Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Txt(c.title, T.strong)
                if (c.optional) Txt("  optional", T.tiny)
            }
            Txt(c.why, T.xsMuted, Modifier.padding(top = 2.dp))
        }
        if (!done) Button(
            if (c == Check.Networks) "Add" else if (c == Check.AlwaysOn) "Open" else "Allow", { fix(c) }, small = true, busy = busy,
            variant = if (c.optional) V.Secondary else V.Primary,
            tip = when (c) {
                Check.Networks -> "Creates two free WARP accounts, one per connection, and adds both networks."
                Check.AlwaysOn -> "Opens Android's VPN settings. Tap the gear next to TwinTunnel."
                else -> "Android asks you to confirm. It only affects TwinTunnel."
            },
        )
    }
}

/** First launch: the checks one screen, then the app. Can be skipped and run again from Settings. */
@Composable
fun SetupWizard(store: Store, onFinish: () -> Unit) {
    val ctx = LocalContext.current
    var tick by remember { mutableIntStateOf(0) }
    val fix = rememberFixer(store) { tick++ }
    val s = store.s
    var boot by remember { mutableStateOf(Prefs(ctx).startAtBoot) }
    val required = Check.entries.filter { !it.optional }
    val left = remember(tick, s?.links?.size) { required.count { !it.done(ctx, s) } }
    Column(Modifier.fillMaxSize().background(C.bg).statusBarsPadding().navigationBarsPadding()) {
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 24.dp)) {
            Ico(R.drawable.ic_logo, C.fg, 36.dp)
            Txt("Set up TwinTunnel", T.h1, Modifier.padding(top = 18.dp))
            Txt(
                "A few phone settings decide whether TwinTunnel can keep both networks busy. Each button opens the right Android screen; come back here after.",
                T.bodyMuted, Modifier.padding(top = 6.dp, bottom = 12.dp),
            )
            Card {
                androidx.compose.runtime.key(tick) {
                    for (c in Check.entries) {
                        CheckRow(c, c.done(ctx, s), fix)
                        if (c != Check.entries.last()) Divider()
                    }
                }
            }
            Spacer(Modifier.height(12.dp))
            Card {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f).padding(end = 8.dp)) {
                        Txt("Start with the phone", T.strong)
                        Txt("Starts quietly after a restart, so tunnels and the proxy are ready.", T.xsMuted, Modifier.padding(top = 2.dp))
                    }
                    Switch(boot, { boot = it; Prefs(ctx).startAtBoot = it }, "Start TwinTunnel in the background every time the phone starts.", "Start with the phone")
                }
            }
        }
        Row(Modifier.fillMaxWidth().padding(16.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Button("Skip for now", { Prefs(ctx).setupDone = true; onFinish() }, Modifier.weight(1f), V.Ghost, tip = "You can run this again from Settings > Phone setup.")
            Button(
                if (left == 0) "Done" else "$left left", { Prefs(ctx).setupDone = true; onFinish() }, Modifier.weight(1f), V.Primary,
                enabled = left == 0, tip = if (left == 0) "Everything TwinTunnel needs is set." else "Finish the steps above, or skip for now.",
            )
        }
    }
}

/** The same checks, in Settings. */
@Composable
fun SetupCard(store: Store, s: State, rerun: () -> Unit) {
    val ctx = LocalContext.current
    var tick by remember { mutableIntStateOf(0) }
    val fix = rememberFixer(store) { tick++ }
    Card {
        Row(Modifier.padding(bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Ico(R.drawable.ic_smartphone); Spacer(Modifier.width(8.dp)); Txt("Phone setup", T.h2, Modifier.weight(1f))
            Button("Run setup", rerun, small = true, variant = V.Ghost, tip = "Show the first-run setup again.")
        }
        androidx.compose.runtime.key(tick) { for (c in Check.entries) CheckRow(c, c.done(ctx, s), fix) }
        if (TunnelVpn.running) Txt("Whole-phone mode is on.", T.xs, color = C.ok)
    }
}
