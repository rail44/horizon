//! The components and the functions a surface is written of: A2UI's basic
//! catalog, and Horizon's own beside it.
//!
//! What is refused of a component ([`crate::validate`]), which others it
//! holds, and what an agent is told there is ([`crate::tools`]) are all
//! read from here.

/// A2UI's basic catalog.
pub const BASIC: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";
/// Horizon's: the basic one's, and those of [`OWN`].
pub const HORIZON: &str = "https://github.com/rail44/horizon/a2ui/catalog.json";

/// What a property takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Text, or what comes to it.
    Text,
    Number,
    Bool,
    /// A list of strings, or what comes to one.
    Strings,
    /// Anything, or what comes to it.
    Any,
    /// Several true or false values, or what comes to each.
    Bools,
    /// Text as written: no binding.
    Literal,
    /// A number as written.
    LiteralNumber,
    /// True or false as written.
    Flag,
    /// One of these.
    OneOf(&'static [&'static str]),
    /// The name of one of [`ICONS`], or where the data has one.
    Icon,
    /// Where the data has a list, and nothing else.
    Rows,
    /// Another component, by its id.
    Child,
    /// Several, by their ids, or one for each item of a list.
    Children,
    /// What a press does.
    Action,
    /// `{title, child}` each.
    Tabs,
    /// `{label, value}` each.
    Options,
    /// `{label, value, align}` each.
    Columns,
}

/// A property of a component, or an argument of a function.
#[derive(Clone, Copy, Debug)]
pub struct Property {
    pub name: &'static str,
    pub kind: Kind,
    pub required: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Component {
    pub name: &'static str,
    /// What an agent is told of it.
    pub says: &'static str,
    pub properties: &'static [Property],
    /// Whether it takes `@checks`.
    pub checked: bool,
}

impl Component {
    pub fn property(&self, name: &str) -> Option<&'static Property> {
        self.properties
            .iter()
            .find(|property| property.name == name)
    }

    /// Whether a person puts a value in: its `value` is written to.
    pub fn is_input(&self) -> bool {
        self.checked && self.name != "Button"
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Function {
    pub name: &'static str,
    pub says: &'static str,
    pub arguments: &'static [Property],
}

const fn needs(name: &'static str, kind: Kind) -> Property {
    Property {
        name,
        kind,
        required: true,
    }
}

const fn takes(name: &'static str, kind: Kind) -> Property {
    Property {
        name,
        kind,
        required: false,
    }
}

const WEIGHT: Property = takes("weight", Kind::LiteralNumber);
const JUSTIFY: Property = takes(
    "justify",
    Kind::OneOf(&[
        "start",
        "center",
        "end",
        "spaceBetween",
        "spaceAround",
        "spaceEvenly",
        "stretch",
    ]),
);
const ALIGN: Property = takes("align", Kind::OneOf(&["start", "center", "end", "stretch"]));

/// The names of the pictures an `Icon` is of.
pub const ICONS: &[&str] = &[
    "accountCircle",
    "add",
    "arrowBack",
    "arrowForward",
    "attachFile",
    "calendarToday",
    "call",
    "camera",
    "check",
    "close",
    "delete",
    "download",
    "edit",
    "event",
    "error",
    "fastForward",
    "favorite",
    "favoriteOff",
    "folder",
    "help",
    "home",
    "info",
    "locationOn",
    "lock",
    "lockOpen",
    "mail",
    "menu",
    "moreVert",
    "moreHoriz",
    "notificationsOff",
    "notifications",
    "pause",
    "payment",
    "person",
    "phone",
    "photo",
    "play",
    "print",
    "refresh",
    "rewind",
    "search",
    "send",
    "settings",
    "share",
    "shoppingCart",
    "skipNext",
    "skipPrevious",
    "star",
    "starHalf",
    "starOff",
    "stop",
    "upload",
    "visibility",
    "visibilityOff",
    "volumeDown",
    "volumeMute",
    "volumeOff",
    "volumeUp",
    "warning",
];

/// The basic catalog's components.
pub const BASICS: &[Component] = &[
    Component {
        name: "Text",
        says: "Text; simple Markdown (bold, headings, lists, inline code) is drawn.",
        properties: &[
            needs("text", Kind::Text),
            takes("variant", Kind::OneOf(&["body", "caption"])),
            WEIGHT,
        ],
        checked: false,
    },
    Component {
        name: "Image",
        says: "An image: a `data:` URL or a file under the session's directory. One on the web \
               is shown as a link, not fetched.",
        properties: &[
            needs("url", Kind::Text),
            takes("description", Kind::Text),
            takes(
                "fit",
                Kind::OneOf(&["contain", "cover", "fill", "none", "scaleDown"]),
            ),
            takes(
                "variant",
                Kind::OneOf(&[
                    "icon",
                    "avatar",
                    "smallFeature",
                    "mediumFeature",
                    "largeFeature",
                    "header",
                ]),
            ),
            WEIGHT,
        ],
        checked: false,
    },
    Component {
        name: "Icon",
        says: "A small picture.",
        properties: &[needs("name", Kind::Icon), WEIGHT],
        checked: false,
    },
    Component {
        name: "Video",
        says: "Shown as a link, not played.",
        properties: &[
            needs("url", Kind::Text),
            takes("posterUrl", Kind::Text),
            WEIGHT,
        ],
        checked: false,
    },
    Component {
        name: "AudioPlayer",
        says: "Shown as a link, not played.",
        properties: &[
            needs("url", Kind::Text),
            takes("description", Kind::Text),
            WEIGHT,
        ],
        checked: false,
    },
    Component {
        name: "Row",
        says: "Its children side by side, on further lines where there is no room.",
        properties: &[needs("children", Kind::Children), JUSTIFY, ALIGN, WEIGHT],
        checked: false,
    },
    Component {
        name: "Column",
        says: "Its children one under another.",
        properties: &[needs("children", Kind::Children), JUSTIFY, ALIGN, WEIGHT],
        checked: false,
    },
    Component {
        name: "List",
        says: "Its children as a list.",
        properties: &[
            needs("children", Kind::Children),
            takes("direction", Kind::OneOf(&["vertical", "horizontal"])),
            ALIGN,
            WEIGHT,
        ],
        checked: false,
    },
    Component {
        name: "Card",
        says: "A box round one child.",
        properties: &[needs("child", Kind::Child), WEIGHT],
        checked: false,
    },
    Component {
        name: "Tabs",
        says: "One child at a time, chosen by its title.",
        properties: &[needs("tabs", Kind::Tabs), WEIGHT],
        checked: false,
    },
    Component {
        name: "Modal",
        says: "`trigger`, which opens `content` over the workspace when pressed.",
        properties: &[
            needs("trigger", Kind::Child),
            needs("content", Kind::Child),
            WEIGHT,
        ],
        checked: false,
    },
    Component {
        name: "Divider",
        says: "A line.",
        properties: &[
            takes("axis", Kind::OneOf(&["horizontal", "vertical"])),
            WEIGHT,
        ],
        checked: false,
    },
    Component {
        name: "Button",
        says: "A press does `action`; `child` is its label, a Text or an Icon.",
        properties: &[
            needs("child", Kind::Child),
            takes(
                "variant",
                Kind::OneOf(&["default", "primary", "borderless"]),
            ),
            needs("action", Kind::Action),
            WEIGHT,
        ],
        checked: true,
    },
    Component {
        name: "TextField",
        says: "Text or a number the person types.",
        properties: &[
            needs("label", Kind::Text),
            needs("value", Kind::Text),
            takes("placeholder", Kind::Text),
            takes(
                "variant",
                Kind::OneOf(&["shortText", "longText", "number", "obscured"]),
            ),
            WEIGHT,
        ],
        checked: true,
    },
    Component {
        name: "CheckBox",
        says: "A true or false value.",
        properties: &[
            needs("label", Kind::Text),
            needs("value", Kind::Bool),
            WEIGHT,
        ],
        checked: true,
    },
    Component {
        name: "ChoicePicker",
        says: "One or several of `options`; its value is always a list of their values.",
        properties: &[
            takes("label", Kind::Text),
            takes(
                "variant",
                Kind::OneOf(&["mutuallyExclusive", "multipleSelection"]),
            ),
            needs("options", Kind::Options),
            needs("value", Kind::Strings),
            takes("displayStyle", Kind::OneOf(&["checkbox", "chips"])),
            takes("filterable", Kind::Flag),
            WEIGHT,
        ],
        checked: true,
    },
    Component {
        name: "Slider",
        says: "A number in a range.",
        properties: &[
            takes("label", Kind::Text),
            takes("min", Kind::LiteralNumber),
            needs("max", Kind::LiteralNumber),
            needs("value", Kind::Number),
            takes("steps", Kind::LiteralNumber),
            WEIGHT,
        ],
        checked: true,
    },
    Component {
        name: "DateTimeInput",
        says: "A date, a time or both, in ISO 8601.",
        properties: &[
            needs("value", Kind::Text),
            takes("enableDate", Kind::Flag),
            takes("enableTime", Kind::Flag),
            takes("min", Kind::Text),
            takes("max", Kind::Text),
            takes("label", Kind::Text),
            WEIGHT,
        ],
        checked: true,
    },
];

/// Horizon's own components.
pub const OWN: &[Component] = &[
    Component {
        name: "Table",
        says: "A row for each item of the list at `rows`; a column's `value` is read in the \
               item, so a relative path is the item's.",
        properties: &[
            needs("columns", Kind::Columns),
            needs("rows", Kind::Rows),
            WEIGHT,
        ],
        checked: false,
    },
    Component {
        name: "Code",
        says: "Source text or a program's output, as it is.",
        properties: &[needs("code", Kind::Text), WEIGHT],
        checked: false,
    },
    Component {
        name: "Diff",
        says: "A unified diff, its lines added and removed told apart.",
        properties: &[needs("patch", Kind::Text), WEIGHT],
        checked: false,
    },
    Component {
        name: "FileLink",
        says: "Opens a file in Horizon; `path` is absolute or under the session's directory.",
        properties: &[
            needs("path", Kind::Text),
            takes("label", Kind::Text),
            WEIGHT,
        ],
        checked: false,
    },
];

/// The functions there are.
pub const FUNCTIONS: &[Function] = &[
    Function {
        name: "required",
        says: "whether `value` is given",
        arguments: &[needs("value", Kind::Any)],
    },
    Function {
        name: "regex",
        says: "whether `value` matches",
        arguments: &[needs("value", Kind::Text), needs("pattern", Kind::Literal)],
    },
    Function {
        name: "length",
        says: "whether text or a list is of a length",
        arguments: &[
            needs("value", Kind::Any),
            takes("min", Kind::Number),
            takes("max", Kind::Number),
        ],
    },
    Function {
        name: "numeric",
        says: "whether a number is in a range",
        arguments: &[
            needs("value", Kind::Number),
            takes("min", Kind::Number),
            takes("max", Kind::Number),
        ],
    },
    Function {
        name: "email",
        says: "whether `value` is an email address",
        arguments: &[needs("value", Kind::Text)],
    },
    Function {
        name: "formatString",
        says: "text with `${/path}`, `${relative}` and `${name(arg: value)}` in it",
        arguments: &[needs("value", Kind::Text)],
    },
    Function {
        name: "formatNumber",
        says: "a number as text",
        arguments: &[
            needs("value", Kind::Number),
            takes("decimals", Kind::Number),
            takes("grouping", Kind::Bool),
        ],
    },
    Function {
        name: "formatCurrency",
        says: "an amount of an ISO 4217 currency",
        arguments: &[
            needs("value", Kind::Number),
            needs("currency", Kind::Text),
            takes("decimals", Kind::Number),
            takes("grouping", Kind::Bool),
        ],
    },
    Function {
        name: "formatDate",
        says: "an ISO 8601 date by a pattern such as `yyyy-MM-dd HH:mm`",
        arguments: &[needs("value", Kind::Any), needs("format", Kind::Text)],
    },
    Function {
        name: "pluralize",
        says: "the text for a count",
        arguments: &[
            needs("value", Kind::Number),
            takes("zero", Kind::Text),
            takes("one", Kind::Text),
            takes("two", Kind::Text),
            takes("few", Kind::Text),
            takes("many", Kind::Text),
            needs("other", Kind::Text),
        ],
    },
    Function {
        name: "and",
        says: "whether all hold",
        arguments: &[needs("values", Kind::Bools)],
    },
    Function {
        name: "or",
        says: "whether one holds",
        arguments: &[needs("values", Kind::Bools)],
    },
    Function {
        name: "not",
        says: "whether it does not hold",
        arguments: &[needs("value", Kind::Bool)],
    },
    Function {
        name: "openUrl",
        says: "opens a web page; only as a button's `functionCall`",
        arguments: &[needs("url", Kind::Text)],
    },
    Function {
        name: "@index",
        says: "an item's place in its list, from 0; only under a list's template",
        arguments: &[takes("offset", Kind::Number)],
    },
];

/// The component `name`.
pub fn component(name: &str) -> Option<&'static Component> {
    (BASICS.iter().chain(OWN)).find(|component| component.name == name)
}

/// The function `name`.
pub fn function(name: &str) -> Option<&'static Function> {
    FUNCTIONS.iter().find(|function| function.name == name)
}
