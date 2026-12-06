//! Attributes whose values cannot be made safe by escaping (ADR 0019,
//! section 5): dynamic values in them are compile errors.

/// Event handler names without their `on` prefix, from the HTML standard
/// (global, window and document event handlers), the CSS, pointer, touch,
/// fullscreen and device specs, SVG 1.1, and legacy engines. Vendor
/// prefixes (`webkit`, `moz`, `ms`) are matched separately.
#[rustfmt::skip]
const EVENTS: &[&str] = &[
    // HTML: GlobalEventHandlers
    "abort", "auxclick", "beforeinput", "beforematch", "beforetoggle", "blur", "cancel", "canplay",
    "canplaythrough", "change", "click", "close", "command", "contextlost", "contextmenu", "contextrestored",
    "copy", "cuechange", "cut", "dblclick", "drag", "dragend", "dragenter", "dragexit", "dragleave", "dragover",
    "dragstart", "drop", "durationchange", "emptied", "ended", "error", "focus", "formdata", "input", "invalid",
    "keydown", "keypress", "keyup", "load", "loadeddata", "loadedmetadata", "loadend", "loadstart", "mousedown",
    "mouseenter", "mouseleave", "mousemove", "mouseout", "mouseover", "mouseup", "mousewheel", "paste", "pause",
    "play", "playing", "progress", "ratechange", "reset", "resize", "scroll", "scrollend", "securitypolicyviolation",
    "seeked", "seeking", "select", "slotchange", "stalled", "submit", "suspend", "timeupdate", "toggle",
    "volumechange", "waiting", "wheel",
    // HTML: WindowEventHandlers and Document
    "afterprint", "beforeprint", "beforeunload", "hashchange", "languagechange", "message", "messageerror",
    "offline", "online", "pagehide", "pagereveal", "pageshow", "pageswap", "popstate", "rejectionhandled",
    "storage", "unhandledrejection", "unload", "readystatechange", "visibilitychange", "DOMContentLoaded",
    // CSS animations and transitions
    "animationstart", "animationend", "animationiteration", "animationcancel", "transitionrun",
    "transitionstart", "transitionend", "transitioncancel", "contentvisibilityautostatechange",
    "scrollsnapchange", "scrollsnapchanging",
    // Pointer, touch, selection, focus, clipboard
    "pointerdown", "pointerup", "pointermove", "pointerover", "pointerout", "pointerenter", "pointerleave",
    "pointercancel", "pointerrawupdate", "gotpointercapture", "lostpointercapture", "pointerlockchange",
    "pointerlockerror", "touchstart", "touchend", "touchmove", "touchcancel", "selectstart", "selectionchange",
    "focusin", "focusout", "beforecopy", "beforecut", "beforepaste", "search",
    // Fullscreen, devices, installation, gamepads, XR
    "fullscreenchange", "fullscreenerror", "deviceorientation", "deviceorientationabsolute", "devicemotion",
    "orientationchange", "appinstalled", "beforeinstallprompt", "gamepadconnected", "gamepaddisconnected",
    "beforexrselect",
    // SVG 1.1 and SMIL
    "begin", "end", "repeat", "zoom", "activate", "svgload", "svgunload", "svgabort", "svgerror", "svgresize",
    "svgscroll", "svgzoom",
    // <marquee> and <dialog>/<details> extras
    "bounce", "finish", "start", "show",
    // Legacy engines (Internet Explorer and others)
    "afterupdate", "beforeactivate", "beforedeactivate", "beforeeditfocus", "beforeupdate", "cellchange",
    "controlselect", "dataavailable", "datasetchanged", "datasetcomplete", "deactivate", "errorupdate",
    "filterchange", "help", "layoutcomplete", "losecapture", "move", "moveend", "movestart", "propertychange",
    "resizeend", "resizestart", "rowenter", "rowexit", "rowsdelete", "rowsinserted", "stop",
];

/// Vendor-prefixed handlers (`onwebkitanimationend`, `onmozfullscreenchange`,
/// `onmspointerdown`, ...) are all treated as event handlers.
const VENDOR_PREFIXES: &[&str] = &["webkit", "moz", "ms"];

/// `on` followed by a letter and a known event name (case-insensitive).
pub(crate) fn is_event_handler(name: &str) -> bool {
    let Some(event) = name.get(..2).filter(|p| p.eq_ignore_ascii_case("on")).map(|_| &name[2..]) else {
        return false;
    };
    if !event.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return false;
    }
    let event = event.to_ascii_lowercase();
    EVENTS.iter().any(|e| e.eq_ignore_ascii_case(&event)) || VENDOR_PREFIXES.iter().any(|p| event.starts_with(p))
}

/// SVG animation elements (lowercase, as the tokenizer reports them).
fn is_svg_animation(tag: &str) -> bool {
    matches!(tag, "animate" | "set" | "animatemotion" | "animatetransform" | "animatecolor")
}

/// Why a dynamic value is refused in attribute `name` of element `tag`, or
/// `None` when the value can be escaped.
pub(crate) fn unsafe_reason(tag: &str, name: &str) -> Option<&'static str> {
    if is_event_handler(name) {
        return Some("is an event handler, which holds script");
    }
    match name {
        "style" => Some("holds CSS"),
        "srcdoc" => Some("holds an HTML document"),
        "values" | "to" | "from" | "by" | "attributename" if is_svg_animation(tag) => {
            Some("drives an SVG animation, which can set any attribute (such as `href`) to a `javascript:` URL")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_handlers_are_on_plus_a_known_event() {
        for name in
            ["onclick", "ONCLICK", "onMouseOver", "onbegin", "onwebkitanimationend", "onmozfullscreenchange", "onerror"]
        {
            assert!(is_event_handler(name), "{name}");
        }
        for name in [
            "on",
            "one",
            "only",
            "onboarding",
            "on-click",
            "on:click",
            "on1",
            "online-status",
            "data-onclick",
            "xonclick",
        ] {
            assert!(!is_event_handler(name), "{name}");
        }
    }

    #[test]
    fn svg_animation_values_are_unsafe() {
        for attr in ["values", "to", "from", "by", "attributename"] {
            assert!(unsafe_reason("animate", attr).is_some(), "{attr}");
            assert!(unsafe_reason("set", attr).is_some(), "{attr}");
        }
        assert!(unsafe_reason("input", "values").is_none());
        assert!(unsafe_reason("a", "to").is_none());
    }
}
