//! A card: a part of a conversation or a thread set on the ground of the
//! view it is in -- an agent's turn, a message sent to it, a post.

use horizon_ui::Class;

mod styles {
    horizon_ui::css_module! {"
        .card { padding: var(--u8); border-radius: var(--radius);
                background: var(--card); box-shadow: var(--shadow-card); }
        .card.sent { background: var(--card-sent); }
    "}
}

/// A card's look: its ground, its corners, its shadow and the room inside
/// it, with no line round it. The element it is put on says where it is
/// and how wide, and how what it holds is laid out.
pub const CARD: Class = styles::CARD;

/// Put with [`CARD`] on a card the owner sent: its ground is toward the
/// accent.
pub const CARD_SENT: Class = styles::SENT;
