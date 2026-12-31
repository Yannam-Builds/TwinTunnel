package app.twintunnel.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import app.twintunnel.R

/** The desktop app's tokens (app/src/index.css). */
object C {
    val bg = Color(0xFF09090B)
    val surface = Color(0xFF111113)
    val surface2 = Color(0xFF18181B)
    val rail = Color(0xFF0C0C0E)
    val line = Color.White.copy(alpha = 0.07f)
    val lineStrong = Color.White.copy(alpha = 0.12f)
    val fg = Color(0xFFFAFAFA)
    val muted = Color(0xFFA1A1AA)
    val faint = Color(0xFF71717A)
    val ok = Color(0xFF4ADE80)
    val bad = Color(0xFFF87171)
    val amber = Color(0xFFFCD34D)
    val amberSoft = Color(0xFFFDE68A)
    val sky = Color(0xFF7DD3FC)
    val hover = Color.White.copy(alpha = 0.06f)
    val PALETTE = listOf(0xFF60A5FA, 0xFFF472B6, 0xFF34D399, 0xFFFBBF24, 0xFFA78BFA, 0xFFFB923C).map { Color(it) }
}

val Geist = FontFamily(
    Font(R.font.geist_400, FontWeight.Normal),
    Font(R.font.geist_500, FontWeight.Medium),
    Font(R.font.geist_600, FontWeight.SemiBold),
)
val GeistMono = FontFamily(
    Font(R.font.geist_mono_400, FontWeight.Normal),
    Font(R.font.geist_mono_500, FontWeight.Medium),
)

object T {
    private fun s(size: TextUnit, weight: FontWeight = FontWeight.Normal, color: Color = C.fg, line: TextUnit = TextUnit.Unspecified, track: TextUnit = TextUnit.Unspecified) =
        TextStyle(fontFamily = Geist, fontSize = size, fontWeight = weight, color = color, lineHeight = line, letterSpacing = track)

    val h1 = s(21.sp, FontWeight.SemiBold, track = (-0.02).em)
    val h2 = s(14.sp, FontWeight.SemiBold, track = (-0.01).em)
    val body = s(14.sp, line = 20.sp)
    val bodyMuted = s(14.sp, color = C.muted, line = 21.sp)
    val sm = s(13.sp, line = 18.sp)
    val xs = s(12.sp, color = C.faint, line = 18.sp)
    val xsMuted = s(12.sp, color = C.muted, line = 18.sp)
    val tiny = s(11.sp, color = C.faint, line = 15.sp)
    val strong = s(14.sp, FontWeight.Medium)
    val title = s(15.sp, FontWeight.SemiBold, track = (-0.01).em)

    /** Numbers: tabular, slightly tight, like `.num` on the desktop. */
    fun num(size: TextUnit, weight: FontWeight = FontWeight.Normal, color: Color = C.fg) =
        TextStyle(fontFamily = GeistMono, fontSize = size, fontWeight = weight, color = color, letterSpacing = (-0.02).em, fontFeatureSettings = "tnum")
}

val LocalToast = staticCompositionLocalOf<Toasts> { error("no toasts") }

@Composable
fun TwinTheme(toasts: Toasts, content: @Composable () -> Unit) {
    CompositionLocalProvider(LocalToast provides toasts, content = content)
}
