//! `#[plugin(..)]`: a plugin described once, in Rust.
//!
//! On a module, it reads what the module declares:
//!
//! - modules marked `#[view(pane)]` (with a `title = ".."` where there
//!   are several, and an `icon = ".."`, an SVG file by its path from the
//!   crate's directory, where it has one): each a view a pane shows, named
//!   by the module -- but one of several marked `#[view(pane, main)]`,
//!   which is named by the plugin as its one view would be -- and what is
//!   that view's --
//!   - its component: the one type of the module's that is a
//!     `horizon_ui::Component`, given of a pane's props those its struct
//!     declares: `state: Accessor<State>`, what the workspace keeps of the
//!     pane, and `on_state: Callback<State>`, to have it keep another. Its
//!     root says the pane's title (`El::title`) and its elements the
//!     pane's commands (`El::commands`), where the shell reads them;
//!   - `struct State`: the pane's state, a WIT record: what the workspace
//!     keeps of the pane and gives the view when the pane is made again
//!     -- not all the view holds, only what says what it shows. (A plugin
//!     whose panes keep nothing has none.) A pane with none kept is given
//!     each field's default;
//!   - a function marked `#[create(..)]`: what a new pane's state is made
//!     from, its parameters being what the host asks for or gives (a
//!     `File`, a `String` or an `Option<String>`, a `WorkingDirectory`);
//! - a module marked `#[view(status_bar)]`: the view the bottom of the
//!   window shows, where the shell shows the plugin named `status-bar`;
//!   its component takes nothing;
//! - functions marked `#[command(..)]` beside it: the plugin's own
//!   commands, which need no pane;
//! - a function marked `#[open(types = [..])]` beside it: what a file of
//!   one of those media types is opened with, when the shell is asked to
//!   open one (a link to it followed). It takes the `File` and gives
//!   nothing.
//!
//! A plugin has a view of a pane, a command of its own, an `open`, a view
//! of the status bar, or any of them together.
//!
//! From those it writes the plugin's WIT world (each view of a pane as
//! the interface `pane-<module>`, the plugin's own commands as
//! `commands`, its `open` as the SDK's `horizon:ui/opener`), hands it to
//! `wit-bindgen` for the bindings, exports the functions through them
//! beside what every plugin exports, and puts a manifest (the name, the
//! title, each command's title and description, how a parameter is asked
//! for, the media types opened, what may be read) in a custom section of
//! the wasm. What crosses to the host is the component's type and that
//! section, as it is for a plugin whose WIT and manifest are written by
//! hand.
//!
//! `access(..)` holds what the plugin is let have that takes saying what
//! of: the directories it may read (`read = [..]`), and those it may
//! write in too (`write = [..]`), one of which may begin with `{data}`,
//! Horizon's own data (`{data}/wiki`), or with `{config}`, the directory
//! Horizon's config file is in (`{config}/flows`); the hosts it fetches from
//! (`fetch = [..]`), and whether it starts programs (`start = true`),
//! each of which its person permits besides
//! (`docs/extension-boundary-design.md`); whether it reads the
//! workspace's sessions (`workspace = true`), whether it acts on any of
//! them, not only those it hosts, and reads them (`sessions = true`), and
//! whether it changes the theme (`theme = true`).
//!
//! `uses = [..]` names the interfaces other extensions provide that it
//! uses, each whole (`"horizon-ext:agent/sessions"`): the world imports
//! it, its WIT read from that extension's `wit` directory beside the
//! plugin's (`../agent/wit`), and its bindings are
//! `horizon_ext::agent::sessions` in the module. The host's own
//! interfaces are in every plugin's world: what the component imports of
//! them is what its code calls, and the host reads that, and what it
//! uses and provides of extensions', from the component's type.
//!
//! `provides = [..]` names the interfaces the plugin provides to other
//! extensions (`docs/agent-as-extension-design.md`), each written by hand
//! in the crate's `wit` directory, whose package is the plugin's own
//! (`horizon-ext:<name>`). The world exports them; the module implements
//! them through wit-bindgen's traits for `HorizonPlugin`
//! (`exports::horizon_ext::<name>::<interface>::Guest`), as for any
//! export. A plugin may provide interfaces and nothing else. One named
//! whole is the SDK's, which the host uses: `"horizon:ui/hosted-sessions"`
//! (`exports::horizon::ui::hosted_sessions::Guest`).
//!
//! An `async` function marked `#[background]` beside the views is work
//! kept off the UI thread (`docs/extension-threads-design.md`): called
//! and awaited as it is written, it runs apart from the plugin's views,
//! given its arguments and giving its result by value, with nothing else
//! shared with what called it and nothing kept from one call to the next.
//! A struct marked `#[background]` is a record such a function takes or
//! gives. (The world imports and exports an interface of them,
//! `background`, which the host has a second instance of the plugin
//! answer, on a thread of its own and without views.)
//!
//! ```ignore
//! #[horizon_ui::plugin(name = "notes", title = "Notes", access(read = ["/"]))]
//! mod notes {
//!     #[view(pane)]
//!     pub mod note {
//!         #[derive(Clone)]
//!         pub struct State {
//!             pub path: Option<String>,
//!         }
//!
//!         pub struct Note {
//!             pub state: Accessor<State>,
//!             pub on_state: Callback<State>,
//!         }
//!
//!         impl Component for Note {
//!             fn view(self) -> El { .. }
//!         }
//!
//!         #[create(file(types = ["text/markdown"]))]
//!         pub fn create(file: File) -> State { .. }
//!     }
//!
//!     #[command(title = "Find a Note", description = "Search the notes.")]
//!     pub fn find_a_note() { .. }
//!
//!     #[open(types = ["text/markdown"])]
//!     pub fn open(file: horizon_ui::guest::File) { .. }
//! }
//! ```

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Tokens};
use quote::quote;
use std::collections::HashSet;
use syn::spanned::Spanned;
use syn::{
    Attribute, Expr, ExprArray, ExprLit, FnArg, Item, ItemFn, ItemMod, ItemStruct, Lit, LitByteStr,
    LitStr, Pat, ReturnType, Type,
};

/// What `#[plugin(..)]` says of the plugin itself.
#[derive(Default)]
struct About {
    name: Option<String>,
    title: Option<String>,
    read: Vec<String>,
    write: Vec<String>,
    /// The hosts it fetches from (`access(fetch = [..])`).
    fetch: Vec<String>,
    /// Whether it starts programs (`access(start = true)`).
    start: bool,
    /// Whether it reads the workspace's sessions
    /// (`access(workspace = true)`).
    workspace: bool,
    /// Whether it acts on any of the workspace's sessions
    /// (`access(sessions = true)`).
    sessions: bool,
    /// Whether it changes the theme (`access(theme = true)`).
    theme: bool,
    /// The interfaces of other extensions' it uses (`uses = [..]`), each
    /// beginning with [`PROVIDED`].
    uses: Vec<String>,
    /// The interfaces it provides to other extensions (`provides = [..]`).
    provides: Vec<String>,
}

/// What the name of an interface an extension provides begins with: the
/// package is the extension's, `horizon-ext:<name>`.
const PROVIDED: &str = "horizon-ext:";

/// A command, as its attribute says it.
struct Command {
    function: syn::Ident,
    title: String,
    description: String,
    destructive: bool,
}

/// The function a file is opened with, and the media types it opens.
struct Opener {
    function: syn::Ident,
    types: Vec<String>,
}

/// The media types one `types = [..]` names, as `#[open(..)]` and a
/// parameter of `#[create(..)]` give them.
fn types_of(meta: syn::meta::ParseNestedMeta) -> syn::Result<Vec<String>> {
    if !meta.path.is_ident("types") {
        return Err(meta.error("`types`"));
    }
    strings(&meta.value()?.parse::<ExprArray>()?)
}

/// Takes `function` in as the opener if it is marked `#[open(..)]`.
fn opener_of(function: &mut ItemFn) -> syn::Result<Option<Opener>> {
    let Some(attribute) = take(&mut function.attrs, "open") else {
        return Ok(None);
    };
    let mut types = Vec::new();
    attribute.parse_nested_meta(|meta| {
        types = types_of(meta)?;
        Ok(())
    })?;
    if types.is_empty() {
        return Err(error(
            attribute.span(),
            "the media types opened: `types = [..]`",
        ));
    }
    let (_, shape) = signature(function)?;
    if shape != "func(file: file)" {
        return Err(error(
            function.sig.span(),
            "takes the file, `file: File`, and gives nothing",
        ));
    }
    Ok(Some(Opener {
        function: function.sig.ident.clone(),
        types,
    }))
}

/// How one parameter of `create` is asked for.
struct Asked {
    parameter: String,
    /// The media types of the files to choose among.
    types: Vec<String>,
}

fn error(span: Span, said: &str) -> syn::Error {
    syn::Error::new(span, said)
}

/// The strings of `["a", "b"]`.
fn strings(array: &ExprArray) -> syn::Result<Vec<String>> {
    (array.elems.iter())
        .map(|element| match element {
            Expr::Lit(ExprLit {
                lit: Lit::Str(text),
                ..
            }) => Ok(text.value()),
            other => Err(error(other.span(), "a string")),
        })
        .collect()
}

/// A name as WIT writes it.
fn kebab(name: &str) -> String {
    name.replace('_', "-")
}

/// A Rust type as the WIT type that carries it.
fn wit(ty: &Type) -> syn::Result<String> {
    carried(ty, &[])
}

/// [`wit`], where the structs `records` names are records.
fn carried(ty: &Type, records: &[String]) -> syn::Result<String> {
    let none = || error(ty.span(), "a type the boundary has no way to carry");
    let Type::Path(path) = ty else {
        return Err(none());
    };
    let last = path.path.segments.last().ok_or_else(none)?;
    let inner = || match &last.arguments {
        syn::PathArguments::AngleBracketed(arguments) => match arguments.args.first() {
            // (Nothing given, or a refusal.)
            Some(syn::GenericArgument::Type(Type::Tuple(unit))) if unit.elems.is_empty() => {
                Ok("_".to_string())
            }
            Some(syn::GenericArgument::Type(inner)) => carried(inner, records),
            _ => Err(none()),
        },
        _ => Err(none()),
    };
    let named = last.ident.to_string();
    if records.contains(&named) {
        return Ok(kebab_of_camel(&named));
    }
    Ok(match named.as_str() {
        "String" => "string".to_string(),
        "bool" => "bool".to_string(),
        "State" => "pane-state".to_string(),
        "File" => "file".to_string(),
        "WorkingDirectory" => "working-directory".to_string(),
        "Option" => format!("option<{}>", inner()?),
        // (What a function gives or refuses, the refusal in words.)
        "Result" => format!("result<{}, string>", inner()?),
        "Vec" => format!("list<{}>", inner()?),
        number @ ("u8" | "u16" | "u32" | "u64" | "s8" | "s16" | "s32" | "s64" | "f32" | "f64") => {
            number.to_string()
        }
        signed @ ("i8" | "i16" | "i32" | "i64") => signed.replacen('i', "s", 1),
        _ => return Err(none()),
    })
}

/// A type's name as WIT writes it: `AgentEntry` is `agent-entry`.
fn kebab_of_camel(name: &str) -> String {
    let mut written = String::new();
    for character in name.chars() {
        if character.is_uppercase() && !written.is_empty() {
            written.push('-');
        }
        written.extend(character.to_lowercase());
    }
    written
}

/// A function's parameter names, and its WIT signature.
fn signature(function: &ItemFn) -> syn::Result<(Vec<syn::Ident>, String)> {
    signature_with(function, &[])
}

/// [`signature`], where the structs `records` names are records.
fn signature_with(function: &ItemFn, records: &[String]) -> syn::Result<(Vec<syn::Ident>, String)> {
    let mut names = Vec::new();
    let mut parameters = Vec::new();
    for argument in &function.sig.inputs {
        let FnArg::Typed(argument) = argument else {
            return Err(error(
                argument.span(),
                "a plugin's function takes no `self`",
            ));
        };
        let Pat::Ident(name) = &*argument.pat else {
            return Err(error(argument.pat.span(), "a parameter with a name"));
        };
        parameters.push(format!(
            "{}: {}",
            kebab(&name.ident.to_string()),
            carried(&argument.ty, records)?
        ));
        names.push(name.ident.clone());
    }
    let result = match &function.sig.output {
        ReturnType::Default => String::new(),
        ReturnType::Type(_, ty) => format!(" -> {}", carried(ty, records)?),
    };
    let asynchronous = match function.sig.asyncness {
        Some(_) => "async ",
        None => "",
    };
    Ok((
        names,
        format!("{asynchronous}func({}){result}", parameters.join(", ")),
    ))
}

/// Takes the attribute named `name` out of `attributes`.
fn take(attributes: &mut Vec<Attribute>, name: &str) -> Option<Attribute> {
    let at = (attributes.iter()).position(|attribute| attribute.path().is_ident(name))?;
    Some(attributes.remove(at))
}

/// The export that hands `function` on, with the bindings' own types.
fn forward(function: &ItemFn, names: &[syn::Ident]) -> Tokens {
    let name = &function.sig.ident;
    let inputs = &function.sig.inputs;
    let output = &function.sig.output;
    match function.sig.asyncness {
        Some(_) => quote! {
            async fn #name(#inputs) #output {
                #name(#(#names),*).await
            }
        },
        None => quote! {
            fn #name(#inputs) #output {
                #name(#(#names),*)
            }
        },
    }
}

/// Commands of one kind: what their attributes said, and what is written
/// for them.
#[derive(Default)]
struct Commands {
    said: Vec<Command>,
    /// Each as a line of its interface.
    lines: Vec<String>,
    /// Each handed on from the bindings' trait.
    functions: Vec<Tokens>,
}

/// What a `#[command(..)]` attribute says: its title, its description,
/// and whether it is destructive.
fn command_of(attribute: &Attribute, function: syn::Ident) -> syn::Result<Command> {
    let (mut title, mut description, mut destructive) = (None, None, false);
    attribute.parse_nested_meta(|meta| {
        if meta.path.is_ident("title") {
            title = Some(meta.value()?.parse::<LitStr>()?.value());
        } else if meta.path.is_ident("description") {
            description = Some(meta.value()?.parse::<LitStr>()?.value());
        } else if meta.path.is_ident("destructive") {
            destructive = true;
        } else {
            return Err(meta.error("`title`, `description` or `destructive`"));
        }
        Ok(())
    })?;
    let said = |what: Option<String>, of: &str| what.ok_or_else(|| error(attribute.span(), of));
    Ok(Command {
        function,
        title: said(title, "a command's `title`")?,
        description: said(description, "a command's `description`")?,
        destructive,
    })
}

impl Commands {
    /// Takes `function` in if it is marked `#[command(..)]`, and says
    /// whether it was.
    fn take(&mut self, function: &mut ItemFn) -> syn::Result<bool> {
        let Some(attribute) = take(&mut function.attrs, "command") else {
            return Ok(false);
        };
        let (names, shape) = signature(function)?;
        // (What it gives is what it answers whoever ran it.)
        if let ReturnType::Type(_, ty) = &function.sig.output
            && wit(ty)? != "result<string, string>"
        {
            return Err(error(
                ty.span(),
                "a command answers `Result<String, String>`, or nothing",
            ));
        }
        self.said
            .push(command_of(&attribute, function.sig.ident.clone())?);
        let written = kebab(&function.sig.ident.to_string());
        self.lines.push(format!("        {written}: {shape};"));
        self.functions.push(forward(function, &names));
        Ok(true)
    }

    /// The interface `name` that exports them, as the world says it;
    /// nothing where there are none.
    fn interface(&self, name: &str) -> String {
        if self.lines.is_empty() {
            return String::new();
        }
        format!(
            "\n    export {name}: interface {{\n{}\n    }}\n",
            self.lines.join("\n")
        )
    }

    /// What the manifest says of them.
    fn described(&self) -> serde_json::Map<String, serde_json::Value> {
        (self.said.iter())
            .map(|command| {
                let said = serde_json::json!({
                    "title": command.title,
                    "description": command.description,
                    "destructive": command.destructive,
                });
                (kebab(&command.function.to_string()), said)
            })
            .collect()
    }
}

/// The name of the interface of a plugin's `#[background]` functions, in
/// the world's own package, and of the one its records are in.
const BACKGROUND: &str = "background";
const BACKGROUND_TYPES: &str = "background-types";

/// What is marked `#[background]`: the functions kept off the UI thread,
/// and the records they take and give.
#[derive(Default)]
struct Background {
    /// The structs that are records, by their names.
    records: Vec<String>,
    /// Each record as the interface declares it.
    declared: Vec<String>,
    /// What is derived for the records.
    derives: Vec<syn::Path>,
    /// Each function as a line of the interface.
    lines: Vec<String>,
    /// Each function as it is written, for the bindings' trait.
    functions: Vec<Tokens>,
}

impl Background {
    /// Whether `attributes` mark what they are on `#[background]`.
    fn marks(attributes: &[Attribute]) -> bool {
        (attributes.iter()).any(|attribute| attribute.path().is_ident("background"))
    }

    /// Takes in a struct marked `#[background]`, and gives the record of
    /// the bindings' under its name in its place.
    fn record(&mut self, mut record: ItemStruct, package: &syn::Ident) -> syn::Result<Item> {
        take(&mut record.attrs, "background");
        let mut fields = Vec::new();
        for field in &record.fields {
            fields.push(format!(
                "        {}: {},",
                kebab(&field_name(field)?.to_string()),
                carried(&field.ty, &self.records)?
            ));
        }
        self.declared.push(format!(
            "    record {} {{\n{}\n    }}\n",
            kebab_of_camel(&record.ident.to_string()),
            fields.join("\n")
        ));
        self.derives.extend(derives_of(Some(&record))?);
        let (visibility, name) = (&record.vis, &record.ident);
        Ok(syn::parse_quote! {
            #visibility use horizon_plugin::#package::background_types::#name;
        })
    }

    /// Takes in a function marked `#[background]`, and gives the function
    /// that calls it where it runs in its place.
    fn function(&mut self, mut function: ItemFn, package: &syn::Ident) -> syn::Result<Item> {
        take(&mut function.attrs, "background");
        if function.sig.asyncness.is_none() {
            return Err(error(
                function.sig.ident.span(),
                "a `#[background]` function is `async`",
            ));
        }
        let (names, shape) = signature_with(&function, &self.records)?;
        let written = kebab(&function.sig.ident.to_string());
        self.lines.push(format!("    {written}: {shape};"));
        let (signature, body) = (&function.sig, &function.block);
        self.functions.push(quote! { #signature #body });
        let (attributes, visibility, name) = (&function.attrs, &function.vis, &signature.ident);
        Ok(syn::parse_quote! {
            #(#attributes)*
            #visibility #signature {
                horizon_plugin::#package::background::#name(#(#names),*).await
            }
        })
    }

    fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The interfaces, as the world's package declares them.
    fn interfaces(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        let mut text = String::new();
        let mut used = String::new();
        if !self.declared.is_empty() {
            text.push_str(&format!(
                "interface {BACKGROUND_TYPES} {{\n{}}}\n\n",
                self.declared.join("\n")
            ));
            let names: Vec<String> = (self.records.iter())
                .map(|record| kebab_of_camel(record))
                .collect();
            used = format!("    use {BACKGROUND_TYPES}.{{{}}};\n\n", names.join(", "));
        }
        text.push_str(&format!(
            "interface {BACKGROUND} {{\n{used}{}\n}}\n\n",
            self.lines.join("\n")
        ));
        text
    }

    /// The export that answers them.
    fn export(&self, package: &syn::Ident) -> Option<Tokens> {
        let functions = &self.functions;
        (!self.is_empty()).then(|| {
            quote! {
                impl exports::horizon_plugin::#package::background::Guest for HorizonPlugin {
                    #(#functions)*
                }
            }
        })
    }
}

/// The view a pane shows, as a `#[view(pane)]` module declares it.
struct Pane {
    /// Its name among the plugin's views: the module's, kebab-case.
    name: String,
    /// What it is called among several (`title = ".."`).
    title: Option<String>,
    /// Its icon, an SVG's text (`icon = ".."`, the file's path from the
    /// crate's directory).
    icon: Option<String>,
    /// Whether it is the one of several the plugin's name names (`main`).
    main: bool,
    /// The module as it is written out: its own items, and the exports
    /// that hand its functions on.
    module: Tokens,
    /// Its interface (`pane-<name>`), as the world says it.
    interface: String,
    asked: Vec<Asked>,
    /// What is derived for `State`, which is the bindings' own record.
    derives: Vec<syn::Path>,
}

/// Where a view is shown, as its module's `#[view(..)]` says.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Pane,
    StatusBar,
}

/// What a view's `#[view(..)]` says beside where it is shown.
#[derive(Default)]
struct Said {
    title: Option<String>,
    /// The icon's file, by its path from the crate's directory.
    icon: Option<LitStr>,
    /// Whether it is the one of several the plugin's name names.
    main: bool,
}

/// The place `module`'s `#[view(..)]` says, and what it says of the view,
/// the attribute taken out; none where it has none.
fn view_of(module: &mut ItemMod) -> syn::Result<Option<(Place, Said)>> {
    let Some(attribute) = take(&mut module.attrs, "view") else {
        return Ok(None);
    };
    let mut place = None;
    let mut said = Said::default();
    attribute.parse_nested_meta(|meta| {
        if meta.path.is_ident("pane") {
            place = Some(Place::Pane);
        } else if meta.path.is_ident("status_bar") {
            place = Some(Place::StatusBar);
        } else if meta.path.is_ident("title") {
            said.title = Some(meta.value()?.parse::<LitStr>()?.value());
        } else if meta.path.is_ident("icon") {
            said.icon = Some(meta.value()?.parse::<LitStr>()?);
        } else if meta.path.is_ident("main") {
            said.main = true;
        } else {
            return Err(meta.error("`pane` or `status_bar`, a `title`, an `icon` and `main`"));
        }
        Ok(())
    })?;
    place.map(|place| Some((place, said))).ok_or_else(|| {
        error(
            attribute.span(),
            "where it is shown: `pane` or `status_bar`",
        )
    })
}

/// The text of the SVG file `path` names, from the crate's directory.
fn icon_of(path: &LitStr) -> syn::Result<String> {
    let directory = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let file = std::path::Path::new(&directory).join(path.value());
    std::fs::read_to_string(&file)
        .map_err(|failed| error(path.span(), &format!("{}: {failed}", file.display())))
}

/// The view's component: the one type of the module that is a
/// `Component` (`impl Component for ..`).
fn component_of(items: &[Item], span: Span) -> syn::Result<syn::Ident> {
    let mut found = (items.iter()).filter_map(|item| match item {
        Item::Impl(implemented) => {
            let (path, _) = implemented.trait_.as_ref()?;
            if path.segments.last()?.ident != "Component" {
                return None;
            }
            match &*implemented.self_ty {
                Type::Path(of) => of.path.get_ident().cloned(),
                _ => None,
            }
        }
        _ => None,
    });
    let component = found.next().ok_or_else(|| {
        error(
            span,
            "a component: a type of the module's that is `impl Component for ..`",
        )
    })?;
    if let Some(other) = found.next() {
        return Err(error(other.span(), "one component for a view"));
    }
    Ok(component)
}

/// What a pane's view declares: its items as they are written out, its
/// state, and the functions the bindings hand on.
#[derive(Default)]
struct Declared {
    /// The module's items, as they are written out.
    kept: Vec<Item>,
    /// Its `State`, where the pane keeps anything.
    record: Option<ItemStruct>,
    /// How each parameter of `create` is asked for.
    asked: Vec<Asked>,
    /// Each exported function, as a line of the interface.
    lines: Vec<String>,
    /// Each handed on from the bindings' trait.
    functions: Vec<Tokens>,
}

impl Declared {
    /// Reads the items of a `#[view(pane)]` module.
    fn of(items: Vec<Item>) -> syn::Result<Self> {
        let mut declared = Self::default();
        for item in items {
            match item {
                Item::Struct(record) if record.ident == "State" => declared.record = Some(record),
                Item::Fn(function) => declared.take(function)?,
                other => declared.kept.push(other),
            }
        }
        Ok(declared)
    }

    /// Takes in `function`: the pane's `create`, or one written out as it
    /// is.
    fn take(&mut self, mut function: ItemFn) -> syn::Result<()> {
        if take(&mut function.attrs, "command").is_some() {
            return Err(error(
                function.sig.ident.span(),
                "a pane's commands are declared on its view's elements (`El::commands`)",
            ));
        }
        let named = function.sig.ident.to_string();
        if named == "state" || named == "mount" {
            return Err(error(
                function.sig.ident.span(),
                "a view is its component: it is given the state as a prop",
            ));
        }
        // (Only what is exported crosses: a function of the module's own
        // takes whatever it likes.)
        let Some(attribute) = take(&mut function.attrs, "create") else {
            self.kept.push(Item::Fn(function));
            return Ok(());
        };
        let (names, shape) = signature(&function)?;
        self.asked.extend(asked_of(&attribute, &names)?);
        if named != "create" {
            return Err(error(function.sig.ident.span(), "named `create`"));
        }
        self.lines.push(format!("        {named}: {shape};"));
        self.functions.push(forward(&function, &names));
        self.kept.push(Item::Fn(function));
        Ok(())
    }
}

/// How each parameter of `create` is asked for, as `file(types = [..])`
/// says: none where the attribute names none.
fn asked_of(attribute: &Attribute, names: &[syn::Ident]) -> syn::Result<Vec<Asked>> {
    if matches!(attribute.meta, syn::Meta::Path(_)) {
        return Ok(Vec::new());
    }
    let mut asked = Vec::new();
    attribute.parse_nested_meta(|meta| {
        let parameter = (meta.path.get_ident())
            .ok_or_else(|| meta.error("a parameter's name"))?
            .to_string();
        let mut types = Vec::new();
        meta.parse_nested_meta(|meta| {
            types = types_of(meta)?;
            Ok(())
        })?;
        if !names.iter().any(|name| *name == parameter) {
            return Err(meta.error("`create` has no such parameter"));
        }
        asked.push(Asked {
            parameter: kebab(&parameter),
            types,
        });
        Ok(())
    })?;
    Ok(asked)
}

/// The props a pane gives the component: its state as the workspace keeps
/// it, and the way to have it keep another -- those the component declares,
/// and no others.
fn props_given(items: &[Item], component: &syn::Ident) -> (Option<Tokens>, Option<Tokens>) {
    let fields: Vec<String> = (items.iter())
        .find_map(|item| match item {
            Item::Struct(declared) if declared.ident == *component => Some(
                (declared.fields.iter())
                    .filter_map(|field| Some(field.ident.as_ref()?.to_string()))
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default();
    let takes = |prop: &str| fields.iter().any(|field| field == prop);
    let state = takes("state").then(|| {
        quote! {
            state: ::horizon_ui::Accessor::from(move || state.get().unwrap_or_default()),
        }
    });
    let on_state = takes("on_state").then(|| {
        quote! {
            on_state: ::horizon_ui::Callback::new(move |now| set_state.set(Some(now))),
        }
    });
    (state, on_state)
}

/// The name of one of a record's fields.
fn field_name(field: &syn::Field) -> syn::Result<&syn::Ident> {
    (field.ident.as_ref()).ok_or_else(|| error(field.span(), "a field with a name"))
}

/// What is derived for `State`, which is the bindings' own record.
fn derives_of(record: Option<&ItemStruct>) -> syn::Result<Vec<syn::Path>> {
    let mut derives = Vec::new();
    for attribute in record.iter().flat_map(|record| &record.attrs) {
        if attribute.path().is_ident("derive") {
            attribute.parse_nested_meta(|meta| {
                derives.push(meta.path);
                Ok(())
            })?;
        }
    }
    Ok(derives)
}

/// The view as it is mounted: its line of the interface, the export that
/// mounts it, and what `State` is given where the pane keeps any.
struct Mount {
    /// Its line of the interface.
    line: &'static str,
    /// The export that mounts the view.
    function: Tokens,
    /// `Default`, `Wave` and `Shown` for the record the bindings make.
    state: Option<Tokens>,
}

/// The view mounted on the state the pane kept, as a signal: the state goes
/// back to the host as the view writes it. Without a state, the view is
/// mounted with none.
fn mount_of(
    record: Option<&ItemStruct>,
    component: &syn::Ident,
    view: &str,
    state_prop: Option<Tokens>,
    on_state_prop: Option<Tokens>,
) -> syn::Result<Mount> {
    let Some(record) = record else {
        return Ok(Mount {
            line: "        mount: func() -> u64;",
            function: quote! {
                fn mount() -> u64 {
                    ::horizon_ui::guest::mount_stateless(|| {
                        ::horizon_ui::Component::view(#component {})
                    })
                }
            },
            state: None,
        });
    };
    // (The component given the state, as the workspace keeps it, and told
    // to keep another.)
    let function = quote! {
        fn mount(state: Option<State>) -> u64 {
            #[allow(unused_variables)]
            ::horizon_ui::guest::mount_pane(state, |state, set_state| {
                ::horizon_ui::Component::view(#component {
                    #state_prop
                    #on_state_prop
                })
            })
        }
    };
    // (Which view it is the state of, for `guest::show`.)
    let shown = quote! {
        impl ::horizon_ui::guest::Shown for State {
            const VIEW: &'static str = #view;
        }
    };
    // (Its WAVE text, as the host keeps it.)
    let mut written = Vec::new();
    for (index, field) in record.fields.iter().enumerate() {
        let name = field_name(field)?;
        let label = format!(
            "{}{}: ",
            if index > 0 { ", " } else { "" },
            kebab(&name.to_string())
        );
        written.push(quote! {
            into.push_str(#label);
            ::horizon_ui::guest::Wave::wave(&self.#name, into);
        });
    }
    // (What a pane with none kept is mounted on: each field's own default.)
    let names = (record.fields.iter()).filter_map(|field| field.ident.as_ref());
    let state = quote! {
        impl ::core::default::Default for State {
            fn default() -> Self {
                Self { #(#names: ::core::default::Default::default()),* }
            }
        }

        impl ::horizon_ui::guest::Wave for State {
            fn wave(&self, into: &mut String) {
                into.push('{');
                #(#written)*
                into.push('}');
            }
        }

        #shown
    };
    Ok(Mount {
        line: "        mount: func(state: option<pane-state>) -> u64;",
        function,
        state: Some(state),
    })
}

/// The record of what a pane keeps, as its interface declares it: nothing
/// where it keeps nothing.
fn record_declared(record: Option<&ItemStruct>) -> syn::Result<String> {
    let Some(record) = record else {
        return Ok(String::new());
    };
    let mut fields = Vec::new();
    for field in &record.fields {
        fields.push(format!(
            "            {}: {},",
            kebab(&field_name(field)?.to_string()),
            wit(&field.ty)?
        ));
    }
    Ok(format!(
        "        record pane-state {{\n{}\n        }}\n\n",
        fields.join("\n")
    ))
}

fn pane_of(
    module: ItemMod,
    title: Option<String>,
    icon: Option<String>,
    main: bool,
) -> syn::Result<Pane> {
    let span = module.ident.span();
    let name = kebab(&module.ident.to_string());
    let interface_name = format!("pane-{name}");
    // (The bindings' module for the interface.)
    let exported = syn::Ident::new(&format!("pane_{}", module.ident), span);
    let (_, items) = module
        .content
        .ok_or_else(|| error(span, "a module with its items in it"))?;
    let component = component_of(&items, span)?;
    let (state_prop, on_state_prop) = props_given(&items, &component);
    let Declared {
        kept,
        record,
        asked,
        mut lines,
        mut functions,
    } = Declared::of(items)?;
    let derives = derives_of(record.as_ref())?;
    let mount = mount_of(
        record.as_ref(),
        &component,
        &name,
        state_prop,
        on_state_prop,
    )?;
    lines.push(mount.line.to_string());
    functions.push(mount.function);
    let state_impls = mount.state;
    let declared = record_declared(record.as_ref())?;
    let interface = format!(
        "\n    export {interface_name}: interface {{\n        use horizon:ui/files.{{file, working-directory}};\n\n\
         {declared}{}\n    }}\n",
        lines.join("\n")
    );
    // (`State` is the record, under the name the module wrote.)
    let state = record.is_some().then(|| {
        quote! {
            #[allow(unused_imports)]
            pub use super::exports::#exported::PaneState as State;
        }
    });
    let (visibility, ident, attributes) = (&module.vis, &module.ident, &module.attrs);
    let module = quote! {
        #(#attributes)*
        #visibility mod #ident {
            // (The host's resources, as the interface names them.)
            #[allow(unused_imports)]
            use super::exports::#exported::*;
            #state

            #(#kept)*

            #state_impls

            impl super::exports::#exported::Guest for super::HorizonPlugin {
                #(#functions)*
            }
        }
    };
    Ok(Pane {
        name,
        title,
        icon,
        main,
        module,
        interface,
        asked,
        derives,
    })
}

/// What the module's items make of the plugin: what is written out as it
/// is, and each thing the plugin has.
struct Parts {
    /// The module's items, as they are written out.
    kept: Vec<Item>,
    panes: Vec<Pane>,
    commands: Commands,
    opener: Option<Opener>,
    /// The module and the component of the view the status bar shows.
    status_bar: Option<(syn::Ident, syn::Ident)>,
    background: Background,
}

impl Parts {
    /// Reads the module's items, taking in each thing the plugin has;
    /// `package` is the bindings' module of the world's package.
    fn of(items: Vec<Item>, package: &syn::Ident) -> syn::Result<Self> {
        let mut parts = Self {
            kept: Vec::new(),
            panes: Vec::new(),
            commands: Commands::default(),
            opener: None,
            status_bar: None,
            background: Background::default(),
        };
        // (A function may be written before a record it takes.)
        parts.background.records = (items.iter())
            .filter_map(|item| match item {
                Item::Struct(record) if Background::marks(&record.attrs) => {
                    Some(record.ident.to_string())
                }
                _ => None,
            })
            .collect();
        for item in items {
            match item {
                Item::Mod(module) => parts.view(module)?,
                Item::Struct(record) if Background::marks(&record.attrs) => {
                    let record = parts.background.record(record, package)?;
                    parts.kept.push(record);
                }
                Item::Fn(function) if Background::marks(&function.attrs) => {
                    let function = parts.background.function(function, package)?;
                    parts.kept.push(function);
                }
                Item::Fn(function) => parts.function(function)?,
                other => parts.kept.push(other),
            }
        }
        Ok(parts)
    }

    /// Takes in a module: a view of a pane, of the status bar, or one
    /// written out as it is.
    fn view(&mut self, mut module: ItemMod) -> syn::Result<()> {
        match view_of(&mut module)? {
            Some((Place::Pane, said)) => {
                let icon = said.icon.as_ref().map(icon_of).transpose()?;
                // (Built again when the icon's file changes.)
                if let Some(path) = &said.icon {
                    let file = format!(
                        "{}/{}",
                        std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default(),
                        path.value()
                    );
                    self.kept.push(syn::parse_quote! {
                        const _: &[u8] = include_bytes!(#file);
                    });
                }
                if said.main && self.panes.iter().any(|pane| pane.main) {
                    return Err(error(
                        module.ident.span(),
                        "one view of a pane is `main`: another is already",
                    ));
                }
                self.panes
                    .push(pane_of(module, said.title, icon, said.main)?)
            }
            Some((Place::StatusBar, _)) => {
                if self.status_bar.is_some() {
                    return Err(error(module.ident.span(), "one view of the status bar"));
                }
                let items = (module.content.as_ref()).map_or(&[][..], |(_, items)| items);
                let component = component_of(items, module.ident.span())?;
                self.status_bar = Some((module.ident.clone(), component));
                self.kept.push(Item::Mod(module));
            }
            None => self.kept.push(Item::Mod(module)),
        }
        Ok(())
    }

    /// Takes in a function: the `open`, a command, or one written out as it
    /// is.
    fn function(&mut self, mut function: ItemFn) -> syn::Result<()> {
        let of_a_view =
            (function.attrs.iter()).any(|attribute| attribute.path().is_ident("create"));
        if of_a_view {
            return Err(error(
                function.sig.ident.span(),
                "in the `#[view(pane)]` module whose state it makes",
            ));
        }
        if let Some(found) = opener_of(&mut function)? {
            if self.opener.is_some() {
                return Err(error(function.sig.ident.span(), "one `#[open(..)]`"));
            }
            self.opener = Some(found);
        } else if take(&mut function.attrs, "call").is_some() {
            return Err(error(
                function.sig.ident.span(),
                "no `#[call]`: a view starts what goes on apart from it as a job \
                 (`horizon_ui::guest::job`)",
            ));
        } else {
            self.commands.take(&mut function)?;
        }
        self.kept.push(Item::Fn(function));
        Ok(())
    }

    /// Whether the plugin has no view, command or `open` at all.
    fn is_empty(&self) -> bool {
        self.panes.is_empty()
            && self.commands.said.is_empty()
            && self.opener.is_none()
            && self.status_bar.is_none()
            && self.background.is_empty()
    }
}

/// The SDK's WIT, as a path from the plugin's crate: every crate that
/// uses `#[plugin(..)]` is `plugins/<name>`.
const SDK_WIT: &str = "../../crates/horizon-ui/wit";

/// The plugin's world, as a plugin's own WIT would say it, and the
/// directories its WIT is read from, each a path from the plugin's crate
/// (which `wit-bindgen` resolves against that crate's
/// `CARGO_MANIFEST_DIR`).
fn world(about: &About, parts: &Parts, package: &str) -> syn::Result<(String, Vec<String>)> {
    let crate_directory = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let mut wit = vec![SDK_WIT.to_string()];
    let mut text = format!(
        "package horizon-plugin:{package};\n\n{}world plugin {{\n    include horizon:ui/imports;\n    include horizon:ui/finder-imports;\n",
        parts.background.interfaces()
    );
    if !parts.background.is_empty() {
        text.push_str(&format!(
            "\n    import {BACKGROUND};\n\n    export {BACKGROUND};\n"
        ));
    }
    let (interfaces, directories) = extensions(about, package)?;
    text.push_str(&interfaces);
    wit.extend(directories);
    for pane in &parts.panes {
        text.push_str(&pane.interface);
    }
    text.push_str(&parts.commands.interface("commands"));
    if parts.opener.is_some() {
        text.push_str("\n    export horizon:ui/opener;\n");
    }
    if parts.status_bar.is_some() {
        text.push_str("\n    export horizon:ui/status-bar;\n");
    }
    text.push_str("}\n");
    Ok((text, distinct(&crate_directory, wit)))
}

/// What the world says of other extensions: the interfaces `uses` imports
/// and `provides` exports, and the directories their WIT is read from,
/// each a path from the plugin's crate.
fn extensions(about: &About, package: &str) -> syn::Result<(String, Vec<String>)> {
    let mut text = String::new();
    let mut wit = Vec::new();
    for used in &about.uses {
        let Some(interface) = used.strip_prefix(PROVIDED) else {
            return Err(syn::Error::new(
                Span::call_site(),
                format!(
                    "`uses` names {used:?}: it names interfaces of other extensions, \
                     `{PROVIDED}<extension>/<interface>`; the host's are every plugin's"
                ),
            ));
        };
        let Some((provider, _)) = interface.split_once('/') else {
            return Err(syn::Error::new(
                Span::call_site(),
                format!(
                    "`uses` names {used:?}: an interface of another extension is \
                     `{PROVIDED}<extension>/<interface>`"
                ),
            ));
        };
        text.push_str(&format!("\n    import {used};\n"));
        wit.push(format!("../{provider}/wit"));
    }
    // (One named whole is the SDK's, such as `horizon:ui/hosted-sessions`;
    // the rest are the plugin's own, declared in its `wit` directory.)
    let mut own = false;
    for provided in &about.provides {
        if provided.contains(':') {
            text.push_str(&format!("\n    export {provided};\n"));
        } else {
            own = true;
            text.push_str(&format!("\n    export {PROVIDED}{package}/{provided};\n"));
        }
    }
    if own {
        wit.push("wit".to_string());
    }
    Ok((text, wit))
}

/// The directories, each once, as they really are: a plugin that uses what
/// it provides names its own twice. Each is a path from the plugin's
/// crate, which `crate_directory` is, so each is canonicalized from there
/// while the path itself is given back as it came.
fn distinct(crate_directory: &str, directories: Vec<String>) -> Vec<String> {
    let mut read = HashSet::new();
    let mut distinct = Vec::new();
    for directory in directories {
        let resolved = std::path::Path::new(crate_directory).join(&directory);
        let same = std::fs::canonicalize(resolved).unwrap_or_else(|_| directory.clone().into());
        if read.insert(same) {
            distinct.push(directory);
        }
    }
    distinct
}

/// The manifest: what the component's type does not carry, as JSON.
fn manifest(about: &About, parts: &Parts, name: &str, title: &str) -> String {
    let mut manifest = serde_json::json!({
        "plugin": { "name": name, "title": title },
        "commands": parts.commands.described(),
        "access": {
            "read": about.read,
            "write": about.write,
            "fetch": about.fetch,
            "start": about.start,
            "workspace": about.workspace,
            "sessions": about.sessions,
            "theme": about.theme,
        },
    });
    if let Some(opener) = &parts.opener {
        manifest["opens"] = serde_json::json!(opener.types);
    }
    manifest["views"] = serde_json::Value::Object(views(&parts.panes));
    manifest.to_string()
}

/// Each view of a pane, as the manifest says it: its title, and how each
/// parameter of its `create` is asked for.
fn views(panes: &[Pane]) -> serde_json::Map<String, serde_json::Value> {
    (panes.iter())
        .map(|pane| {
            let created: serde_json::Map<String, serde_json::Value> = (pane.asked.iter())
                .map(|asked| {
                    let said = serde_json::json!({ "types": asked.types });
                    (asked.parameter.to_string(), said)
                })
                .collect();
            let said = serde_json::json!({
                "title": pane.title,
                "icon": pane.icon,
                "main": pane.main,
                "create": created,
            });
            (pane.name.clone(), said)
        })
        .collect()
}

/// What the plugin exports beside its views: its commands, its `open`, and
/// its status bar, each where it has one.
struct Exports {
    commands: Option<Tokens>,
    opener: Option<Tokens>,
    status_bar: Option<Tokens>,
}

/// What the plugin exports beside its views, where it has each.
fn exports(parts: &Parts) -> Exports {
    let commands = (!parts.commands.functions.is_empty()).then(|| {
        let functions = &parts.commands.functions;
        quote! {
            impl exports::commands::Guest for HorizonPlugin {
                #(#functions)*
            }
        }
    });
    let opener = parts.opener.as_ref().map(|opener| {
        let function = &opener.function;
        quote! {
            impl exports::horizon::ui::opener::Guest for HorizonPlugin {
                fn open(file: ::horizon_ui::guest::File) {
                    #function(file)
                }
            }
        }
    });
    let status_bar = parts.status_bar.as_ref().map(|(module, component)| {
        quote! {
            impl exports::horizon::ui::status_bar::Guest for HorizonPlugin {
                fn mount() -> u64 {
                    ::horizon_ui::guest::mount_stateless(|| {
                        ::horizon_ui::Component::view(#module::#component {})
                    })
                }
            }
        }
    });
    Exports {
        commands,
        opener,
        status_bar,
    }
}

/// What is derived for every record of the bindings': once each.
fn derived<'a>(panes: &'a [Pane], background: &'a Background) -> Vec<&'a syn::Path> {
    let mut said = HashSet::new();
    let mut derives = Vec::new();
    for derive in (panes.iter().flat_map(|pane| &pane.derives)).chain(&background.derives) {
        if said.insert(quote!(#derive).to_string()) {
            derives.push(derive);
        }
    }
    derives
}

fn expand(about: About, module: ItemMod) -> syn::Result<Tokens> {
    let name = about
        .name
        .as_deref()
        .ok_or_else(|| error(Span::call_site(), "`name = \"..\"`"))?;
    let title = about
        .title
        .as_deref()
        .ok_or_else(|| error(Span::call_site(), "`title = \"..\"`"))?;
    let (_, items) = module
        .content
        .ok_or_else(|| error(module.ident.span(), "a module with its items in it"))?;
    // (The world's package is not the plugin's `horizon-ext:<name>`, which
    // the plugin's own `wit` directory declares when it provides
    // interfaces.)
    let package = kebab(name);
    let package_module = syn::Ident::new(&package.replace('-', "_"), Span::call_site());
    let parts = Parts::of(items, &package_module)?;
    if parts.is_empty() && about.provides.is_empty() {
        return Err(error(
            module.ident.span(),
            "a module marked `#[view(..)]`, a function marked `#[command(..)]`, \
             `#[open(..)]` or `#[background]`, or `provides = [..]`",
        ));
    }

    let (text, wit) = world(&about, &parts, &package)?;
    let manifest = manifest(&about, &parts, name, title);
    let length = manifest.len();
    let manifest = LitByteStr::new(manifest.as_bytes(), Span::call_site());

    // Another extension's interface has its bindings made here.
    let generated: Vec<&String> = about.uses.iter().collect();
    // (The boundary's own WIT is the SDK's, `crates/horizon-ui/wit` from
    // the plugin's crate.)
    let world_name = format!("horizon-plugin:{package}/plugin");
    let Exports {
        commands: commands_export,
        opener: opener_export,
        status_bar: status_bar_export,
    } = exports(&parts);
    let derives = derived(&parts.panes, &parts.background);
    let background_export = parts.background.export(&package_module);
    let kept = &parts.kept;
    let pane = parts.panes.iter().map(|pane| &pane.module);
    let (visibility, ident, attributes) = (&module.vis, &module.ident, &module.attrs);
    Ok(quote! {
        #(#attributes)*
        #visibility mod #ident {
            ::wit_bindgen::generate!({
                inline: #text,
                path: [#(#wit),*],
                world: #world_name,
                // What every plugin imports is the SDK's own bindings.
                with: {
                    "horizon:ui/document": ::horizon_ui::guest::bindings::horizon::ui::document,
                    "horizon:ui/desktop": ::horizon_ui::guest::bindings::horizon::ui::desktop,
                    "horizon:ui/pane": ::horizon_ui::guest::bindings::horizon::ui::pane,
                    "horizon:ui/files": ::horizon_ui::guest::bindings::horizon::ui::files,
                    "horizon:ui/theme": ::horizon_ui::guest::bindings::horizon::ui::theme,
                    "horizon:ui/sessions": ::horizon_ui::guest::bindings::horizon::ui::sessions,
                    "horizon:ui/session-control": ::horizon_ui::guest::bindings::horizon::ui::session_control,
                    "horizon:ui/modal": ::horizon_ui::guest::bindings::horizon::ui::modal,
                    "horizon:ui/workspace": ::horizon_ui::guest::bindings::horizon::ui::workspace,
                    "horizon:ui/keys": ::horizon_ui::guest::bindings::horizon::ui::keys,
                    "horizon:ui/jobs": ::horizon_ui::guest::bindings::horizon::ui::jobs,
                    "horizon:ui/agent-program": ::horizon_ui::guest::bindings::horizon::ui::agent_program,
                    "horizon:ui/settings": ::horizon_ui::guest::bindings::horizon::ui::settings,
                    "horizon:ui/process": ::horizon_ui::guest::bindings::horizon::ui::process,
                    "horizon:ui/drawing": ::horizon_ui::guest::bindings::horizon::ui::drawing,
                    // (A listing holds a stream, so the finder is bound
                    // from a world of its own in the SDK.)
                    "horizon:ui/finder": ::horizon_ui::guest::finder,
                    // (Its directory is a descriptor of WASI's.)
                    "wasi:filesystem/types@0.3.0": ::horizon_ui::guest::finder_bindings::wasi::filesystem::types,
                    "wasi:clocks/system-clock@0.3.0": ::horizon_ui::guest::finder_bindings::wasi::clocks::system_clock,
                    "wasi:clocks/types@0.3.0": ::horizon_ui::guest::finder_bindings::wasi::clocks::types,
                    #(#generated: generate,)*
                },
                additional_derives: [#(#derives),*],
            });

            #(#kept)*

            #(#pane)*

            struct HorizonPlugin;

            #commands_export

            #opener_export

            #status_bar_export

            #background_export

            export!(HorizonPlugin);
            // What every plugin exports.
            ::horizon_ui::export_view!();

            /// The manifest, as a custom section of the wasm.
            #[unsafe(link_section = "horizon:manifest")]
            #[used]
            static HORIZON_MANIFEST: [u8; #length] = *#manifest;
        }
    })
}

/// Expands `#[plugin(..)]` on a module.
pub(crate) fn plugin(arguments: TokenStream, input: TokenStream) -> TokenStream {
    let mut about = About::default();
    let parser = syn::meta::parser(|meta| {
        if meta.path.is_ident("name") {
            about.name = Some(meta.value()?.parse::<LitStr>()?.value());
        } else if meta.path.is_ident("title") {
            about.title = Some(meta.value()?.parse::<LitStr>()?.value());
        } else if meta.path.is_ident("access") {
            meta.parse_nested_meta(|meta| {
                if meta.path.is_ident("read") {
                    about.read = strings(&meta.value()?.parse::<ExprArray>()?)?;
                    Ok(())
                } else if meta.path.is_ident("write") {
                    about.write = strings(&meta.value()?.parse::<ExprArray>()?)?;
                    Ok(())
                } else if meta.path.is_ident("fetch") {
                    about.fetch = strings(&meta.value()?.parse::<ExprArray>()?)?;
                    Ok(())
                } else if meta.path.is_ident("start") {
                    about.start = meta.value()?.parse::<syn::LitBool>()?.value();
                    Ok(())
                } else if meta.path.is_ident("workspace") {
                    about.workspace = meta.value()?.parse::<syn::LitBool>()?.value();
                    Ok(())
                } else if meta.path.is_ident("sessions") {
                    about.sessions = meta.value()?.parse::<syn::LitBool>()?.value();
                    Ok(())
                } else if meta.path.is_ident("theme") {
                    about.theme = meta.value()?.parse::<syn::LitBool>()?.value();
                    Ok(())
                } else {
                    Err(meta.error(
                        "`read`, `write`, `fetch`, `start`, `workspace`, `sessions` or `theme`",
                    ))
                }
            })?;
        } else if meta.path.is_ident("uses") {
            about.uses = strings(&meta.value()?.parse::<ExprArray>()?)?;
        } else if meta.path.is_ident("provides") {
            about.provides = strings(&meta.value()?.parse::<ExprArray>()?)?;
        } else {
            return Err(
                meta.error("`name`, `title`, `access(..)`, `uses = [..]` or `provides = [..]`")
            );
        }
        Ok(())
    });
    syn::parse_macro_input!(arguments with parser);
    let module = syn::parse_macro_input!(input as ItemMod);
    match expand(about, module) {
        Ok(expanded) => expanded.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another extension's WIT and the plugin's own are named from the
    /// plugin's crate, beside it.
    #[test]
    fn extensions_names_each_wit_from_the_plugins_crate() {
        let about = About {
            uses: vec!["horizon-ext:agent/sessions".to_string()],
            provides: vec!["sessions".to_string()],
            ..About::default()
        };
        let (text, wit) = extensions(&about, "notes").unwrap();
        assert_eq!(wit, vec!["../agent/wit".to_string(), "wit".to_string()]);
        assert!(text.contains("import horizon-ext:agent/sessions;"));
        assert!(text.contains("export horizon-ext:notes/sessions;"));
    }

    /// Two paths that are one directory are read once, though the paths
    /// stay as they came.
    #[test]
    fn distinct_reads_a_directory_once() {
        let root =
            std::env::temp_dir().join(format!("horizon-ui-macros-distinct-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("plugin")).unwrap();
        std::fs::create_dir_all(root.join("sdk/wit")).unwrap();
        let crate_directory = root.join("plugin").to_string_lossy().into_owned();
        let directories = vec![
            "../sdk/wit".to_string(),
            "../sdk/./wit".to_string(),
            "wit".to_string(),
        ];
        assert_eq!(
            distinct(&crate_directory, directories),
            vec!["../sdk/wit".to_string(), "wit".to_string()]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
