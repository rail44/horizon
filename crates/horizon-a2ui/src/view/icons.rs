//! The pictures of the basic catalog's icons: Phosphor's
//! (<https://phosphoricons.com>, MIT) nearest to each name, each the file
//! the set gives out (`icons/phosphor`, with the set's license).

use horizon_components::GivenIcon;
use horizon_ui::El;

macro_rules! icon {
    ($file:literal) => {
        include_str!(concat!("../../icons/phosphor/", $file, ".svg"))
    };
}

/// The picture `name` is of; none for a name that is none's.
pub(super) fn icon(name: &str) -> Option<El> {
    let file = match name {
        "accountCircle" => icon!("user-circle"),
        "add" => icon!("plus"),
        "arrowBack" => icon!("arrow-left"),
        "arrowForward" => icon!("arrow-right"),
        "attachFile" => icon!("paperclip"),
        "calendarToday" => icon!("calendar-blank"),
        "call" => icon!("phone"),
        "camera" => icon!("camera"),
        "check" => icon!("check"),
        "close" => icon!("x"),
        "delete" => icon!("trash"),
        "download" => icon!("download-simple"),
        "edit" => icon!("pencil-simple"),
        "event" => icon!("calendar-check"),
        "error" => icon!("warning-circle"),
        "fastForward" => icon!("fast-forward"),
        "favorite" => icon!("heart"),
        "favoriteOff" => icon!("heart-break"),
        "folder" => icon!("folder"),
        "help" => icon!("question"),
        "home" => icon!("house"),
        "info" => icon!("info"),
        "locationOn" => icon!("map-pin"),
        "lock" => icon!("lock"),
        "lockOpen" => icon!("lock-open"),
        "mail" => icon!("envelope-simple"),
        "menu" => icon!("list"),
        "moreVert" => icon!("dots-three-vertical"),
        "moreHoriz" => icon!("dots-three"),
        "notificationsOff" => icon!("bell-slash"),
        "notifications" => icon!("bell"),
        "pause" => icon!("pause"),
        "payment" => icon!("credit-card"),
        "person" => icon!("user"),
        "phone" => icon!("device-mobile"),
        "photo" => icon!("image"),
        "play" => icon!("play"),
        "print" => icon!("printer"),
        "refresh" => icon!("arrow-clockwise"),
        "rewind" => icon!("rewind"),
        "search" => icon!("magnifying-glass"),
        "send" => icon!("paper-plane-tilt"),
        "settings" => icon!("gear"),
        "share" => icon!("share-network"),
        "shoppingCart" => icon!("shopping-cart"),
        "skipNext" => icon!("skip-forward"),
        "skipPrevious" => icon!("skip-back"),
        "star" => icon!("star"),
        "starHalf" => icon!("star-half"),
        "starOff" => icon!("star"),
        "stop" => icon!("stop"),
        "upload" => icon!("upload-simple"),
        "visibility" => icon!("eye"),
        "visibilityOff" => icon!("eye-slash"),
        "volumeDown" => icon!("speaker-low"),
        "volumeMute" => icon!("speaker-none"),
        "volumeOff" => icon!("speaker-slash"),
        "volumeUp" => icon!("speaker-high"),
        "warning" => icon!("warning"),
        _ => return None,
    };
    GivenIcon(file.to_string()).view()
}
