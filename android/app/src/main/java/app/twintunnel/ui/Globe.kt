package app.twintunnel.ui

import android.graphics.Paint
import androidx.compose.animation.core.Easing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.updateTransition
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalWindowInfo
import app.twintunnel.R
import kotlinx.coroutines.flow.collectLatest
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.min
import kotlin.math.sin

// Fractional center and radius in short-edge units. Keep the limb cropped in portrait.
private data class Pose(val x: Float, val y: Float, val radius: Float, val opacity: Float)

private fun pose(page: Page): Pose = when (page) {
    Page.Overview -> Pose(.88f, 1.01f, .78f, .92f)
    Page.Networks -> Pose(.98f, .42f, .68f, .81f)
    // @personal-begin
    Page.Search -> Pose(.50f, 1.07f, .77f, .83f)
    // @personal-end
    Page.Downloads -> Pose(.59f, 1.20f, .88f, .88f)
    Page.Phone -> Pose(.08f, .98f, .70f, .82f)
    Page.Settings -> Pose(.93f, 1.04f, .65f, .65f)
}

private val glide = tween<Float>(435, easing = Easing { t -> t * t * (3f - 2f * t) })

/** A single layer outside the page fade. Each target change starts at the current pose. */
@Composable
fun Globe(page: Page, visible: Boolean, torrent: Boolean = false) {
    val resources = LocalContext.current.resources
    val earth = remember {
        val raw = resources.openRawResource(R.raw.globe_land).use { it.readBytes() }
        Earth(ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN))
    }
    val motion = updateTransition(if (torrent) Pose(.16f, .93f, .61f, .52f) else pose(page), label = "Globe")
    val x by motion.animateFloat({ glide }, label = "longitude anchor") { it.x }
    val y by motion.animateFloat({ glide }, label = "latitude anchor") { it.y }
    val radius by motion.animateFloat({ glide }, label = "radius") { it.radius }
    val opacity by motion.animateFloat({ glide }, label = "opacity") { it.opacity }
    var elapsed by remember { mutableLongStateOf(0L) }
    val focused = LocalWindowInfo.current.isWindowFocused
    LaunchedEffect(visible, focused) {
        if (!visible || !focused) return@LaunchedEffect
        val scale = coroutineContext[MotionDurationScale]
        snapshotFlow { scale?.scaleFactor ?: 1f }.collectLatest { factor ->
            if (factor <= 0f) return@collectLatest
            var previous = withFrameNanos { it }
            while (true) withFrameNanos { now ->
                elapsed = (elapsed + ((now - previous) / factor.toDouble()).toLong()) % 100_000_000_000L
                previous = now
            }
        }
    }
    // Read animated state only in draw, so neither the lists nor the cards recompose per frame.
    Canvas(Modifier.fillMaxSize().graphicsLayer { clip = true }) {
        earth.paint(drawContext.canvas.nativeCanvas, size.width, size.height, density,
            x * size.width, y * size.height, radius * size.minDimension, opacity, elapsed)
    }
}

// Natural Earth, public domain. globe_land.bin is the base tier of app/native/assets/atlas/land.bin
// (skip its 4-byte little-endian count, take that many signed i16 XYZ triples).
private class Earth(bytes: ByteBuffer) {
    private val points = FloatArray(bytes.remaining() / 2) { bytes.short / 32767f }
    private val brush = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = android.graphics.Color.WHITE
        strokeCap = Paint.Cap.ROUND
    }
    // Batch by depth instead of allocating a point or making a Canvas call per dot.
    private val batches = Array(8) { FloatArray(points.size / 3 * 2) }
    private val counts = IntArray(batches.size)
    private val sinLat = sin(34.0 * PI / 180).toFloat()
    private val cosLat = cos(34.0 * PI / 180).toFloat()
    private val sinTilt = sin(26.0 * PI / 180).toFloat()
    private val cosTilt = cos(26.0 * PI / 180).toFloat()

    fun paint(canvas: android.graphics.Canvas, width: Float, height: Float, density: Float,
              cx: Float, cy: Float, r: Float, alpha: Float, nanos: Long) {
        val angle = 40.0 * PI / 180 + nanos * (2 * PI / 100_000_000_000.0)
        val c = cos(angle).toFloat()
        val s = sin(angle).toFloat()
        counts.fill(0)
        for (i in points.indices step 3) {
            val x = c * points[i] - s * points[i + 2]
            val z = s * points[i] + c * points[i + 2]
            val depth = sinLat * points[i + 1] + cosLat * z
            if (depth <= 0f) continue
            val y = cosLat * points[i + 1] - sinLat * z
            val px = cx + r * (cosTilt * x + sinTilt * y)
            val py = cy + r * (sinTilt * x - cosTilt * y)
            if (px < -density || py < -density || px > width + density || py > height + density) continue
            val bucket = min((depth * batches.size).toInt(), batches.lastIndex)
            val out = batches[bucket]
            out[counts[bucket]++] = px
            out[counts[bucket]++] = py
        }
        for (i in batches.indices) {
            if (counts[i] == 0) continue
            val depth = (i + .5f) / batches.size
            brush.strokeWidth = (.64f + depth * 1.03f) * min(density * 1.15f, r / 260f)
            brush.alpha = ((29f + 106f * depth) * alpha).toInt()
            canvas.drawPoints(batches[i], 0, counts[i], brush)
        }
    }
}
