package app.twintunnel.ui

import androidx.annotation.DrawableRes
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.PopupProperties
import app.twintunnel.R
import kotlinx.coroutines.delay

val R8 = RoundedCornerShape(8.dp)
val R12 = RoundedCornerShape(12.dp)
val R16 = RoundedCornerShape(16.dp)

@Composable
fun Txt(text: String, style: TextStyle = T.body, modifier: Modifier = Modifier, maxLines: Int = Int.MAX_VALUE, color: Color? = null) {
    BasicText(text, modifier, style = if (color != null) style.copy(color = color) else style, maxLines = maxLines, overflow = TextOverflow.Ellipsis)
}

@Composable
fun Ico(@DrawableRes res: Int, tint: Color = C.muted, size: Dp = 16.dp, modifier: Modifier = Modifier) {
    Image(painterResource(res), null, modifier.size(size), colorFilter = ColorFilter.tint(tint))
}

@Composable
fun Card(modifier: Modifier = Modifier, padding: Dp = 16.dp, accent: Color? = null, content: @Composable ColumnScope.() -> Unit) {
    Column(
        modifier.fillMaxWidth().clip(R16).background(C.surface.copy(alpha = .64f))
            .let { if (accent != null) it.drawBehind { drawRect(accent, size = androidx.compose.ui.geometry.Size(3.dp.toPx(), size.height)) } else it }
            .border(1.dp, C.line, R16).padding(padding),
        content = content,
    )
}

// ---- tips: what hover tooltips are on the desktop, a long press is here ----

private class Above : PopupPositionProvider {
    override fun calculatePosition(anchorBounds: IntRect, windowSize: IntSize, layoutDirection: LayoutDirection, popupContentSize: IntSize): IntOffset {
        val x = (anchorBounds.center.x - popupContentSize.width / 2).coerceIn(16, (windowSize.width - popupContentSize.width - 16).coerceAtLeast(16))
        val above = anchorBounds.top - popupContentSize.height - 12
        val y = if (above > 60) above else anchorBounds.bottom + 12
        return IntOffset(x, y)
    }
}

@Composable
private fun TipBubble(text: String, onGone: () -> Unit) {
    LaunchedEffect(text) {
        delay(3500)
        onGone()
    }
    Popup(popupPositionProvider = remember { Above() }, onDismissRequest = onGone, properties = PopupProperties(focusable = false)) {
        Box(
            Modifier.widthIn(max = 300.dp).clip(R8).background(C.surface2).border(1.dp, C.lineStrong, R8)
                .padding(horizontal = 12.dp, vertical = 8.dp),
        ) { Txt(text, T.xsMuted) }
    }
}

/**
 * The base of every control: tap does `onClick`, a long press shows `tip`. With no `onClick` the
 * area only answers the long press (for numbers and labels that explain themselves).
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun Tap(
    modifier: Modifier = Modifier,
    tip: String? = null,
    onClick: (() -> Unit)? = null,
    enabled: Boolean = true,
    shape: Shape? = null,
    role: Role? = null,
    label: String? = null,
    content: @Composable BoxScope.(pressed: Boolean) -> Unit,
) {
    var show by remember { mutableStateOf(false) }
    val haptic = LocalHapticFeedback.current
    val src = remember { MutableInteractionSource() }
    val pressed by src.collectIsPressedAsState()
    val longPress = { if (tip != null) { haptic.performHapticFeedback(HapticFeedbackType.LongPress); show = true } }
    val m = when {
        onClick != null -> modifier.combinedClickable(
            interactionSource = src, indication = null, enabled = enabled, role = role,
            onLongClick = if (tip != null) longPress else null, onClick = onClick,
        )
        tip != null -> modifier.pointerInput(tip) { detectTapGestures(onLongPress = { longPress() }) }
        else -> modifier
    }.let { if (label != null) it.semantics { contentDescription = label } else it }
    Box(m.let { if (shape != null) it.clip(shape) else it }) {
        content(pressed && enabled)
        if (shape != null && pressed && enabled) Box(Modifier.matchParentSize().background(C.hover))
    }
    if (show && tip != null) TipBubble(tip) { show = false }
}

/** A label or number that explains itself on a long press. */
@Composable
fun Tip(tip: String, modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    Tap(modifier, tip = tip) { content() }
}

// ---- buttons ----

enum class V { Primary, Secondary, Ghost, Danger }

@Composable
fun Button(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    variant: V = V.Secondary,
    @DrawableRes icon: Int? = null,
    enabled: Boolean = true,
    busy: Boolean = false,
    small: Boolean = false,
    tip: String? = null,
) {
    val (bg, fg) = when (variant) {
        V.Primary -> C.fg to C.bg
        V.Secondary -> Color.White.copy(alpha = 0.06f) to C.fg
        V.Ghost -> Color.Transparent to C.muted
        V.Danger -> C.bad.copy(alpha = 0.15f) to C.bad
    }
    Tap(
        modifier.alpha(if (enabled) 1f else 0.45f).clip(R8).background(bg).let { if (variant == V.Secondary) it.border(1.dp, C.line, R8) else it },
        tip = tip, onClick = if (busy) ({}) else onClick, enabled = enabled, shape = R8, role = Role.Button,
    ) {
        Row(
            Modifier.align(Alignment.Center).heightIn(min = if (small) 36.dp else 44.dp).padding(horizontal = if (small) 12.dp else 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
        ) {
            if (busy) Spinner(fg) else if (icon != null) Ico(icon, fg)
            Txt(text, (if (small) T.sm else T.body).copy(fontWeight = FontWeight.Medium), color = fg, maxLines = 1)
        }
    }
}

@Composable
fun IconBtn(@DrawableRes icon: Int, tip: String, onClick: () -> Unit, modifier: Modifier = Modifier, tint: Color = C.muted, enabled: Boolean = true) {
    Tap(modifier.size(40.dp).alpha(if (enabled) 1f else 0.4f), tip = tip, onClick = onClick, enabled = enabled, shape = R8, role = Role.Button, label = tip) {
        Ico(icon, tint, 18.dp, Modifier.align(Alignment.Center))
    }
}

@Composable
fun Spinner(color: Color = C.fg, size: Dp = 14.dp) {
    val t = rememberInfiniteTransition(label = "spin")
    val a by t.animateFloat(0f, 360f, infiniteRepeatable(tween(700, easing = LinearEasing)), label = "a")
    Canvas(Modifier.size(size)) {
        drawArc(color, a, 270f, false, style = Stroke(width = 2.dp.toPx(), cap = StrokeCap.Round))
    }
}

// ---- switch, checkbox ----

@Composable
fun Switch(checked: Boolean, onChange: (Boolean) -> Unit, tip: String, label: String, enabled: Boolean = true) {
    val x by animateDpAsState(if (checked) 18.dp else 2.dp, tween(200), label = "thumb")
    Tap(Modifier.alpha(if (enabled) 1f else 0.4f), tip = tip, onClick = { onChange(!checked) }, enabled = enabled, role = Role.Switch, label = label) {
        // a 44dp touch target around the 36x20 track
        Box(Modifier.size(width = 48.dp, height = 44.dp), contentAlignment = Alignment.Center) {
            Box(Modifier.size(width = 36.dp, height = 20.dp).clip(RoundedCornerShape(10.dp)).background(if (checked) C.fg else Color.White.copy(alpha = 0.1f))) {
                Box(Modifier.offset(x = x, y = 2.dp).size(16.dp).clip(RoundedCornerShape(8.dp)).background(if (checked) C.bg else Color.White))
            }
        }
    }
}

/** `checked`: true, false, or null for "some". */
@Composable
fun Check(checked: Boolean?, onChange: (Boolean) -> Unit, tip: String, label: String, enabled: Boolean = true) {
    Tap(tip = tip, onClick = { onChange(checked != true) }, role = Role.Checkbox, label = label, enabled = enabled) {
        Box(Modifier.size(40.dp), contentAlignment = Alignment.Center) {
            val on = checked != false
            Box(
                Modifier.size(18.dp).clip(RoundedCornerShape(5.dp))
                    .background(if (checked == true) C.fg else if (checked == null) C.fg.copy(alpha = 0.7f) else Color.Transparent)
                    .border(1.dp, if (on) Color.Transparent else C.lineStrong, RoundedCornerShape(5.dp)),
                contentAlignment = Alignment.Center,
            ) {
                if (checked == true) Ico(R.drawable.ic_check, C.bg, 13.dp)
                if (checked == null) Box(Modifier.size(width = 9.dp, height = 2.dp).background(C.bg))
            }
        }
    }
}

// ---- text input ----

@Composable
fun Input(
    value: String,
    onChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    placeholder: String = "",
    mono: Boolean = false,
    singleLine: Boolean = true,
    minLines: Int = 1,
    number: Boolean = false,
    suffix: String? = null,
    @DrawableRes leading: Int? = null,
    onDone: (() -> Unit)? = null,
    onBlur: (() -> Unit)? = null,
    enabled: Boolean = true,
) {
    var focused by remember { mutableStateOf(false) }
    val style = (if (mono) T.num(13.sp) else T.body).copy(color = C.fg)
    BasicTextField(
        value, onChange,
        modifier.fillMaxWidth().onFocusChanged {
            if (focused && !it.isFocused) onBlur?.invoke()
            focused = it.isFocused
        },
        textStyle = style,
        enabled = enabled,
        singleLine = singleLine,
        minLines = minLines,
        cursorBrush = SolidColor(C.fg),
        keyboardOptions = KeyboardOptions(keyboardType = if (number) KeyboardType.Decimal else KeyboardType.Uri.takeIf { singleLine } ?: KeyboardType.Text, imeAction = if (singleLine) ImeAction.Done else ImeAction.Default, autoCorrectEnabled = false),
        keyboardActions = KeyboardActions(onDone = { onDone?.invoke() }),
        decorationBox = { inner ->
            Row(
                Modifier.clip(R8).background(Color.White.copy(alpha = 0.04f)).border(1.dp, if (focused) C.lineStrong else C.line, R8)
                    .heightIn(min = 42.dp).padding(horizontal = 12.dp, vertical = 10.dp),
                verticalAlignment = if (singleLine) Alignment.CenterVertically else Alignment.Top,
            ) {
                if (leading != null) { Ico(leading, C.faint); Spacer(Modifier.width(8.dp)) }
                Box(Modifier.weight(1f)) {
                    if (value.isEmpty()) Txt(placeholder, style.copy(color = C.faint), maxLines = if (singleLine) 1 else 10)
                    inner()
                }
                if (suffix != null) Txt(suffix, T.xs)
            }
        },
    )
}

@Composable
fun Label(text: String, help: String? = null, hint: String? = null) {
    Row(Modifier.fillMaxWidth().padding(bottom = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        Txt(text, T.sm.copy(fontWeight = FontWeight.Medium))
        if (help != null) Tap(Modifier.padding(start = 4.dp), tip = help, onClick = {}) { Txt("?", T.tiny, Modifier.padding(4.dp)) }
        Spacer(Modifier.weight(1f))
        if (hint != null) Txt(hint, T.xs)
    }
}

// ---- sheets, confirm, menus ----

/** A dialog that slides up from the bottom, like the desktop's dialogs but for a thumb. */
@Composable
fun Sheet(onDismiss: () -> Unit, title: String, description: String? = null, scroll: Boolean = true, error: String? = null, content: @Composable ColumnScope.() -> Unit) {
    Dialog(onDismiss, DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Box(Modifier.fillMaxSize().clickable(remember { MutableInteractionSource() }, null, onClick = onDismiss), contentAlignment = Alignment.BottomCenter) {
            Column(
                Modifier.fillMaxWidth().heightIn(max = 760.dp).clip(RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp))
                    .background(C.surface).border(1.dp, C.lineStrong, RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp))
                    .clickable(remember { MutableInteractionSource() }, null) {}
                    .navigationBarsPadding().imePadding()
                    .padding(horizontal = 20.dp).padding(top = 10.dp, bottom = 16.dp),
            ) {
                Box(Modifier.align(Alignment.CenterHorizontally).size(width = 36.dp, height = 4.dp).clip(RoundedCornerShape(2.dp)).background(C.lineStrong))
                Row(Modifier.padding(top = 12.dp, bottom = 14.dp), verticalAlignment = Alignment.Top) {
                    Column(Modifier.weight(1f)) {
                        Txt(title, T.title, maxLines = 2)
                        if (description != null) Txt(description, T.bodyMuted.copy(fontSize = 13.sp), Modifier.padding(top = 4.dp))
                    }
                    IconBtn(R.drawable.ic_x, "Close", onDismiss, Modifier.offset(x = 8.dp, y = (-8).dp))
                }
                if (error != null) Txt(error, T.sm, Modifier.padding(bottom = 10.dp).semantics {
                    liveRegion = androidx.compose.ui.semantics.LiveRegionMode.Polite
                }, maxLines = 3, color = C.bad)
                if (scroll) Column(Modifier.verticalScroll(rememberScrollState()), content = content)
                else Column(content = content)
            }
        }
    }
}

@Composable
fun Confirm(title: String, body: String, confirm: String, onConfirm: () -> Unit, onDismiss: () -> Unit, danger: Boolean = true, extra: (@Composable ColumnScope.() -> Unit)? = null) {
    Sheet(onDismiss, title, body) {
        extra?.invoke(this)
        Row(Modifier.fillMaxWidth().padding(top = 18.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Button("Cancel", onDismiss, Modifier.weight(1f), V.Ghost)
            Button(confirm, { onConfirm(); onDismiss() }, Modifier.weight(1f), if (danger) V.Danger else V.Primary)
        }
    }
}

class MenuItem(val text: String, val tip: String, @DrawableRes val icon: Int? = null, val danger: Boolean = false, val selected: Boolean = false, val onClick: () -> Unit)

private class Below : PopupPositionProvider {
    override fun calculatePosition(anchorBounds: IntRect, windowSize: IntSize, layoutDirection: LayoutDirection, popupContentSize: IntSize): IntOffset {
        val x = (anchorBounds.right - popupContentSize.width).coerceIn(12, (windowSize.width - popupContentSize.width - 12).coerceAtLeast(12))
        val below = anchorBounds.bottom + 6
        val y = if (below + popupContentSize.height < windowSize.height - 24) below else (anchorBounds.top - popupContentSize.height - 6).coerceAtLeast(24)
        return IntOffset(x, y)
    }
}

/** An icon button that opens a list of actions; each action explains itself on a long press. */
@Composable
fun Menu(@DrawableRes icon: Int, tip: String, items: List<Any>, header: (@Composable ColumnScope.(close: () -> Unit) -> Unit)? = null) {
    var open by remember { mutableStateOf(false) }
    Box {
        IconBtn(icon, tip, { open = true })
        if (open) Popup(popupPositionProvider = remember { Below() }, onDismissRequest = { open = false }, properties = PopupProperties(focusable = true)) {
            Column(Modifier.widthIn(min = 220.dp, max = 300.dp).clip(R12).background(C.surface2).border(1.dp, C.lineStrong, R12).padding(4.dp)) {
                header?.invoke(this) { open = false }
                for (it in items) when (it) {
                    is MenuItem -> Tap(Modifier.fillMaxWidth(), tip = it.tip, onClick = { open = false; it.onClick() }, shape = R8) { _ ->
                        Row(Modifier.fillMaxWidth().heightIn(min = 42.dp).padding(horizontal = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                            if (it.icon != null) { Ico(it.icon, if (it.danger) C.bad else C.muted); Spacer(Modifier.width(10.dp)) }
                            Txt(it.text, T.body, Modifier.weight(1f), color = if (it.danger) C.bad else C.fg)
                            if (it.selected) Box(Modifier.size(6.dp).clip(RoundedCornerShape(3.dp)).background(C.fg))
                        }
                    }
                    is String -> if (it == "-") Box(Modifier.fillMaxWidth().padding(vertical = 4.dp).height(1.dp).background(C.line))
                    else Txt(it, T.xs, Modifier.padding(start = 10.dp, top = 6.dp, bottom = 4.dp))
                }
            }
        }
    }
}

// ---- toasts ----

class Toasts {
    class Item(val id: Long, val text: String, val bad: Boolean)
    val items = mutableStateListOf<Item>()
    private var n = 0L
    fun ok(text: String) = add(text, false)
    fun error(text: String) = add(text, true)
    private fun add(text: String, bad: Boolean) {
        items.add(Item(++n, text, bad))
        while (items.size > 3) items.removeAt(0)
    }
}

@Composable
fun ToastHost(toasts: Toasts, modifier: Modifier = Modifier) {
    Column(modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        for (t in toasts.items) androidx.compose.runtime.key(t.id) {
            var visible by remember { mutableStateOf(false) }
            LaunchedEffect(Unit) {
                visible = true
                delay(if (t.bad) 6000 else 3200)
                visible = false
                delay(250)
                toasts.items.remove(t)
            }
            AnimatedVisibility(visible, enter = fadeIn() + slideInVertically { it / 2 }, exit = fadeOut() + slideOutVertically { it / 2 }) {
                Row(
                    Modifier.fillMaxWidth().clip(R12).background(C.surface2).border(1.dp, C.lineStrong, R12)
                        .clickable { toasts.items.remove(t) }.padding(horizontal = 14.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(Modifier.size(7.dp).clip(RoundedCornerShape(4.dp)).background(if (t.bad) C.bad else C.ok))
                    Spacer(Modifier.width(10.dp))
                    Txt(t.text, T.sm)
                }
            }
        }
    }
}

// ---- small pieces ----

@Composable
fun Dot(color: Color, size: Dp = 8.dp, modifier: Modifier = Modifier) {
    Box(modifier.size(size).clip(RoundedCornerShape(size / 2)).background(color))
}

@Composable
fun Bar(fraction: Float, color: Color, modifier: Modifier = Modifier, height: Dp = 6.dp) {
    Box(modifier.fillMaxWidth().height(height).clip(RoundedCornerShape(height / 2)).background(Color.White.copy(alpha = 0.06f))) {
        Box(Modifier.fillMaxWidth(fraction.coerceIn(0f, 1f)).height(height).clip(RoundedCornerShape(height / 2)).background(color))
    }
}

@Composable
fun Divider(modifier: Modifier = Modifier) = Box(modifier.fillMaxWidth().height(1.dp).background(C.line))

@Composable
fun Note(text: String, color: Color = C.amberSoft, modifier: Modifier = Modifier) {
    Box(modifier.fillMaxWidth().clip(R12).background(C.amber.copy(alpha = 0.1f)).border(1.dp, C.amber.copy(alpha = 0.2f), R12).padding(12.dp)) {
        Txt(text, T.xs, color = color)
    }
}

@Composable
fun Pill(text: String, color: Color, @DrawableRes icon: Int? = null) {
    Row(Modifier.clip(RoundedCornerShape(50)).background(Color.White.copy(alpha = 0.05f)).padding(horizontal = 9.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        if (icon != null) { Ico(icon, color, 13.dp); Spacer(Modifier.width(5.dp)) }
        Txt(text, T.xs.copy(fontWeight = FontWeight.Medium), color = color, maxLines = 1)
    }
}

@Composable
fun Header(title: String, sub: String, action: (@Composable RowScope.() -> Unit)? = null) {
    Column(Modifier.fillMaxWidth().padding(bottom = 18.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Txt(title, T.h1, Modifier.weight(1f))
            action?.invoke(this)
        }
        Txt(sub, T.bodyMuted, Modifier.padding(top = 4.dp))
    }
}
