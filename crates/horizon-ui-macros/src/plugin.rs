//! `#[plugin(..)]`: a plugin described once, in Rust.
//!
//! On a module, it reads what the module declares:
//!
//! - `mod pane`: the view a pane shows, and what is that view's --
//!   - `struct State`: the pane's state, a WIT record: what the workspace
//!     keeps of the pane and gives its `mount` when the pane is made
//!     again -- not all the view holds, only what says what it shows;
//!   - `fn mount`: the view, given the state as a signal (an
//!     `Accessor<Option<State>>` and its `Setter`): what it writes goes
//!     to the workspace. It gives a `horizon_ui::guest::Mounted`, the view
//!     with its title and what carries out its commands. (A plugin whose
//!     panes keep nothing has no `State`, and its `mount` takes nothing.)
//!   - `enum Command`: the commands of a pane that shows the view, each a
//!     variant marked `#[command(..)]`, carried out where the cursor's
//!     pane does by the `run` its `mount` gave;
//!   - a function marked `#[create(..)]`: what a new pane's state is made
//!     from, its parameters being what the host asks for or gives (a
//!     `File`, a `String` or an `Option<String>`, a `WorkingDirectory`);
//! - functions marked `#[command(..)]` beside it: the plugin's own
//!   commands, which need no pane;
//! - a function marked `#[open(types = [..])]` beside it: what a file of
//!   one of those media types is opened with, when the shell is asked to
//!   open one (a link to it followed). It takes the `File` and gives
//!   nothing.
//! - a function marked `#[status_bar]` beside it: the view the bottom of
//!   the window shows, its root node, where the shell shows the plugin
//!   named `status-bar`. It takes nothing.
//! - `async` functions marked `#[call]` beside it: what the plugin runs
//!   apart from its view (`horizon:ui/calls`), each in an instance of its
//!   own that goes once the function has returned. They give nothing.
//!
//! A plugin has a `mod pane`, a command of its own, an `open`, a status
//! bar, or any of them together.
//!
//! From those it writes the plugin's WIT world (the view as the
//! interface `pane`, its commands as `pane-commands`, the plugin's own as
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
//! Horizon's own data (`{data}/wiki`).
//!
//! `uses = [..]` names what of the host's beyond the document it uses --
//! an interface (`"sessions"`), or one function or resource of one
//! (`"session-control.show"`, `"modal.modal"`); the host gives it nothing
//! else of those, and refuses a name it has not. It names, too, an
//! interface another extension provides, whole
//! (`"horizon-ext:agent/sessions"`): the world imports it, its WIT read
//! from that extension's `wit` directory beside this crate's
//! (`../agent/wit`), and its bindings are `horizon_ext::agent::sessions`
//! in the module.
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
//! ```ignore
//! #[horizon_ui::plugin(name = "notes", title = "Notes", access(read = ["/"]))]
//! mod notes {
//!     pub mod pane {
//!         #[derive(Clone)]
//!         pub struct State {
//!             pub path: Option<String>,
//!         }
//!
//!         #[derive(Clone, Copy)]
//!         pub enum Command {
//!             #[command(title = "Back", description = "Go back.")]
//!             Back,
//!         }
//!
//!         pub fn mount(
//!             state: Accessor<Option<State>>,
//!             set_state: Setter<Option<State>>,
//!         ) -> Mounted<Command> { .. }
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
    /// What of the host's beyond the document it uses (`uses = [..]`):
    /// an interface, or one function or resource of one
    /// (`interface.item`). The host checks the names. One that begins
    /// with [`PROVIDED`] is another extension's interface.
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

/// Takes `function` in as the status bar's view if it is marked
/// `#[status_bar]`.
fn status_bar_of(function: &mut ItemFn) -> syn::Result<Option<syn::Ident>> {
    let Some(attribute) = take(&mut function.attrs, "status_bar") else {
        return Ok(None);
    };
    let (_, shape) = signature(function)?;
    if shape != "func() -> u64" {
        return Err(error(
            attribute.span(),
            "takes nothing and gives the view's root node, `-> u64`",
        ));
    }
    Ok(Some(function.sig.ident.clone()))
}

/// Takes `function` in as the opener if it is marked `#[open(..)]`.
fn opener_of(function: &mut ItemFn) -> syn::Result<Option<Opener>> {
    let Some(attribute) = take(&mut function.attrs, "open") else {
        return Ok(None);
    };
    let mut types = Vec::new();
    attribute.parse_nested_meta(|meta| {
        if meta.path.is_ident("types") {
            types = strings(&meta.value()?.parse::<ExprArray>()?)?;
            Ok(())
        } else {
            Err(meta.error("`types`"))
        }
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
    let none = || error(ty.span(), "a type the boundary has no way to carry");
    let Type::Path(path) = ty else {
        return Err(none());
    };
    let last = path.path.segments.last().ok_or_else(none)?;
    let inner = || match &last.arguments {
        syn::PathArguments::AngleBracketed(arguments) => match arguments.args.first() {
            Some(syn::GenericArgument::Type(inner)) => wit(inner),
            _ => Err(none()),
        },
        _ => Err(none()),
    };
    Ok(match last.ident.to_string().as_str() {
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

/// A function's parameters as (name, type), and its WIT signature.
fn signature(function: &ItemFn) -> syn::Result<(Vec<syn::Ident>, String)> {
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
            wit(&argument.ty)?
        ));
        names.push(name.ident.clone());
    }
    let result = match &function.sig.output {
        ReturnType::Default => String::new(),
        ReturnType::Type(_, ty) => format!(" -> {}", wit(ty)?),
    };
    Ok((names, format!("func({}){result}", parameters.join(", "))))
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
    quote! {
        fn #name(#inputs) #output {
            #name(#(#names),*)
        }
    }
}

/// The functions marked `#[call]`: each as a line of the `calls`
/// interface, and handed on from the bindings' trait as one of the
/// plugin's tasks.
#[derive(Default)]
struct Calls {
    lines: Vec<String>,
    functions: Vec<Tokens>,
}

impl Calls {
    /// Takes `function` in if it is marked `#[call]`, and says whether it
    /// was.
    fn take(&mut self, function: &mut ItemFn) -> syn::Result<bool> {
        let Some(attribute) = take(&mut function.attrs, "call") else {
            return Ok(false);
        };
        if function.sig.asyncness.is_none() {
            return Err(error(attribute.span(), "an `async fn`"));
        }
        if !matches!(function.sig.output, ReturnType::Default) {
            return Err(error(
                function.sig.output.span(),
                "a call that gives nothing",
            ));
        }
        let (names, shape) = signature(function)?;
        let written = kebab(&function.sig.ident.to_string());
        self.lines.push(format!("        {written}: {shape};"));
        let name = &function.sig.ident;
        let inputs = &function.sig.inputs;
        self.functions.push(quote! {
            fn #name(#inputs) {
                ::horizon_ui::guest::spawn_call(#name(#(#names),*));
            }
        });
        Ok(true)
    }

    fn interface(&self) -> String {
        if self.lines.is_empty() {
            return String::new();
        }
        format!(
            "\n    export calls: interface {{\n{}\n    }}\n",
            self.lines.join("\n")
        )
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

/// `name` (`UpperCamelCase`) in `snake_case`.
fn snake(name: &str) -> String {
    let mut written = String::new();
    for (index, character) in name.chars().enumerate() {
        if character.is_uppercase() && index > 0 {
            written.push('_');
        }
        written.extend(character.to_lowercase());
    }
    written
}

impl Commands {
    /// Takes the variants of a pane's `enum Command` in, each marked
    /// `#[command(..)]`: carried out by what the mounted view gives
    /// (`Mounted::run`).
    fn take_variants(&mut self, declared: &mut syn::ItemEnum) -> syn::Result<()> {
        for variant in &mut declared.variants {
            let attribute = take(&mut variant.attrs, "command")
                .ok_or_else(|| error(variant.ident.span(), "a command marked `#[command(..)]`"))?;
            if !matches!(variant.fields, syn::Fields::Unit) {
                return Err(error(variant.fields.span(), "a command that takes nothing"));
            }
            let function =
                syn::Ident::new(&snake(&variant.ident.to_string()), variant.ident.span());
            self.said.push(command_of(&attribute, function.clone())?);
            self.lines
                .push(format!("        {}: func();", kebab(&function.to_string())));
            let variant = &variant.ident;
            self.functions.push(quote! {
                fn #function() {
                    ::horizon_ui::guest::run_command(Command::#variant);
                }
            });
        }
        Ok(())
    }

    /// Takes `function` in if it is marked `#[command(..)]`, and says
    /// whether it was.
    fn take(&mut self, function: &mut ItemFn) -> syn::Result<bool> {
        let Some(attribute) = take(&mut function.attrs, "command") else {
            return Ok(false);
        };
        let (names, shape) = signature(function)?;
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

/// The view a pane shows, as `mod pane` declares it.
struct Pane {
    /// The module as it is written out: its own items, and the exports
    /// that hand its functions on.
    module: Tokens,
    /// The interface `pane`, as the world says it.
    interface: String,
    commands: Commands,
    asked: Vec<Asked>,
    /// What is derived for `State`, which is the bindings' own record.
    derives: Vec<syn::Path>,
}

fn pane_of(module: ItemMod) -> syn::Result<Pane> {
    let span = module.ident.span();
    let (_, items) = module
        .content
        .ok_or_else(|| error(span, "a module with its items in it"))?;
    let mut kept = Vec::new();
    let mut record = None::<ItemStruct>;
    let mut lines = Vec::new();
    let mut functions = Vec::new();
    let mut commands = Commands::default();
    let mut asked = Vec::new();
    let mut mounts = false;

    for item in items {
        match item {
            Item::Struct(declared) if declared.ident == "State" => record = Some(declared),
            Item::Enum(mut declared) if declared.ident == "Command" => {
                commands.take_variants(&mut declared)?;
                kept.push(Item::Enum(declared));
            }
            Item::Fn(mut function) => {
                if take(&mut function.attrs, "command").is_some() {
                    return Err(error(
                        function.sig.ident.span(),
                        "a pane's commands are the variants of its `enum Command`",
                    ));
                }
                let named = function.sig.ident.to_string();
                if named == "state" {
                    return Err(error(
                        function.sig.ident.span(),
                        "no `fn state`: `mount` is given the state as a signal",
                    ));
                }
                let created = take(&mut function.attrs, "create");
                if named == "mount" {
                    mounts = true;
                    kept.push(Item::Fn(function));
                    continue;
                }
                // (Only what is exported crosses: a function of the
                // module's own takes whatever it likes.)
                let Some(attribute) = created else {
                    kept.push(Item::Fn(function));
                    continue;
                };
                let (names, shape) = signature(&function)?;
                // (How each parameter is asked for: `file(types = [..])`.)
                if !matches!(attribute.meta, syn::Meta::Path(_)) {
                    attribute.parse_nested_meta(|meta| {
                        let parameter = (meta.path.get_ident())
                            .ok_or_else(|| meta.error("a parameter's name"))?
                            .to_string();
                        let mut types = Vec::new();
                        meta.parse_nested_meta(|meta| {
                            if meta.path.is_ident("types") {
                                types = strings(&meta.value()?.parse::<ExprArray>()?)?;
                                Ok(())
                            } else {
                                Err(meta.error("`types`"))
                            }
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
                }
                if named != "create" {
                    return Err(error(function.sig.ident.span(), "named `create`"));
                }
                lines.push(format!("        {named}: {shape};"));
                functions.push(forward(&function, &names));
                kept.push(Item::Fn(function));
            }
            other => kept.push(other),
        }
    }
    if !mounts {
        return Err(error(span, "`fn mount`"));
    }
    // (The record is the bindings' own: what is derived for `State` is
    // derived for that.)
    let mut derives = Vec::<syn::Path>::new();
    for attribute in record.iter().flat_map(|record| &record.attrs) {
        if attribute.path().is_ident("derive") {
            attribute.parse_nested_meta(|meta| {
                derives.push(meta.path);
                Ok(())
            })?;
        }
    }
    // The view mounted on the state the pane kept, as a signal: the state
    // goes back to the host as the view writes it.
    let wave = match &record {
        Some(record) => {
            lines.push("        mount: func(state: option<pane-state>) -> u64;".to_string());
            functions.push(quote! {
                fn mount(state: Option<State>) -> u64 {
                    ::horizon_ui::guest::mount_pane(state, self::mount)
                }
            });
            // (Its WAVE text, as the host keeps it.)
            let mut written = Vec::new();
            for (index, field) in record.fields.iter().enumerate() {
                let name = (field.ident.as_ref())
                    .ok_or_else(|| error(field.span(), "a field with a name"))?;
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
            Some(quote! {
                impl ::horizon_ui::guest::Wave for State {
                    fn wave(&self, into: &mut String) {
                        into.push('{');
                        #(#written)*
                        into.push('}');
                    }
                }
            })
        }
        None => {
            lines.push("        mount: func() -> u64;".to_string());
            functions.push(quote! {
                fn mount() -> u64 {
                    ::horizon_ui::guest::mount_stateless(self::mount)
                }
            });
            None
        }
    };

    let mut declared = String::new();
    if let Some(record) = &record {
        let mut fields = Vec::new();
        for field in &record.fields {
            let name =
                (field.ident.as_ref()).ok_or_else(|| error(field.span(), "a field with a name"))?;
            fields.push(format!(
                "            {}: {},",
                kebab(&name.to_string()),
                wit(&field.ty)?
            ));
        }
        declared = format!(
            "        record pane-state {{\n{}\n        }}\n\n",
            fields.join("\n")
        );
    }
    let interface = format!(
        "\n    export pane: interface {{\n        use horizon:ui/files.{{file, working-directory}};\n\n\
         {declared}{}\n    }}\n",
        lines.join("\n")
    );
    // (`State` is the record, under the name the module wrote.)
    let state = record.is_some().then(|| {
        quote! {
            #[allow(unused_imports)]
            use super::exports::pane::PaneState as State;
        }
    });
    let commands_export = (!commands.functions.is_empty()).then(|| {
        let functions = &commands.functions;
        quote! {
            impl super::exports::pane_commands::Guest for super::HorizonPlugin {
                #(#functions)*
            }
        }
    });
    let (visibility, ident, attributes) = (&module.vis, &module.ident, &module.attrs);
    let module = quote! {
        #(#attributes)*
        #visibility mod #ident {
            // (The host's resources, as the interface names them.)
            #[allow(unused_imports)]
            use super::exports::pane::*;
            #state

            #(#kept)*

            #wave

            impl super::exports::pane::Guest for super::HorizonPlugin {
                #(#functions)*
            }

            #commands_export
        }
    };
    Ok(Pane {
        module,
        interface,
        commands,
        asked,
        derives,
    })
}

fn expand(about: About, module: ItemMod) -> syn::Result<Tokens> {
    let name = about
        .name
        .ok_or_else(|| error(Span::call_site(), "`name = \"..\"`"))?;
    let title = about
        .title
        .ok_or_else(|| error(Span::call_site(), "`title = \"..\"`"))?;
    let (_, items) = module
        .content
        .ok_or_else(|| error(module.ident.span(), "a module with its items in it"))?;

    let mut kept = Vec::new();
    let mut pane = None::<Pane>;
    let mut commands = Commands::default();
    let mut opener = None::<Opener>;
    let mut status_bar = None::<syn::Ident>;
    let mut calls = Calls::default();
    for item in items {
        match item {
            Item::Mod(inner) if inner.ident == "pane" => {
                if pane.is_some() {
                    return Err(error(inner.ident.span(), "one `mod pane`"));
                }
                pane = Some(pane_of(inner)?);
            }
            Item::Fn(mut function) => {
                let of_the_pane = function.sig.ident == "mount"
                    || function.sig.ident == "state"
                    || (function.attrs.iter()).any(|attribute| attribute.path().is_ident("create"));
                if of_the_pane {
                    return Err(error(
                        function.sig.ident.span(),
                        "in `mod pane`: it is the view's a pane shows",
                    ));
                }
                if let Some(found) = opener_of(&mut function)? {
                    if opener.is_some() {
                        return Err(error(function.sig.ident.span(), "one `#[open(..)]`"));
                    }
                    opener = Some(found);
                } else if let Some(found) = status_bar_of(&mut function)? {
                    if status_bar.is_some() {
                        return Err(error(function.sig.ident.span(), "one `#[status_bar]`"));
                    }
                    status_bar = Some(found);
                } else if calls.take(&mut function)? {
                } else {
                    commands.take(&mut function)?;
                }
                kept.push(Item::Fn(function));
            }
            other => kept.push(other),
        }
    }
    if pane.is_none()
        && commands.said.is_empty()
        && opener.is_none()
        && status_bar.is_none()
        && about.provides.is_empty()
    {
        return Err(error(
            module.ident.span(),
            "a `mod pane`, a function marked `#[command(..)]`, `#[open(..)]` or \
             `#[status_bar]`, or `provides = [..]`",
        ));
    }

    // The world, as a plugin's own WIT would say it. (Its package is not
    // the plugin's `horizon-ext:<name>`, which the plugin's own `wit`
    // directory declares when it provides interfaces.)
    let package = kebab(&name);
    let crate_directory = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let mut wit = vec![concat!(env!("CARGO_MANIFEST_DIR"), "/../horizon-ui/wit").to_string()];
    let mut text = format!(
        "package horizon-plugin:{package};\n\nworld plugin {{\n    include horizon:ui/imports;\n"
    );
    for used in &about.uses {
        let Some(interface) = used.strip_prefix(PROVIDED) else {
            continue;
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
        wit.push(format!("{crate_directory}/../{provider}/wit"));
    }
    // (One named whole is the SDK's, such as `horizon:ui/hosted-sessions`.)
    for provided in &about.provides {
        match provided.contains(':') {
            true => text.push_str(&format!("\n    export {provided};\n")),
            false => text.push_str(&format!("\n    export {PROVIDED}{package}/{provided};\n")),
        }
    }
    if about
        .provides
        .iter()
        .any(|provided| !provided.contains(':'))
    {
        wit.push(format!("{crate_directory}/wit"));
    }
    // (A plugin that uses what it provides names its own directory twice.)
    let mut read = Vec::new();
    wit.retain(|directory| {
        let same = std::fs::canonicalize(directory).unwrap_or_else(|_| directory.into());
        let new = !read.contains(&same);
        read.push(same);
        new
    });
    if let Some(pane) = &pane {
        text.push_str(&pane.interface);
        text.push_str(&pane.commands.interface("pane-commands"));
    }
    text.push_str(&commands.interface("commands"));
    text.push_str(&calls.interface());
    if opener.is_some() {
        text.push_str("\n    export horizon:ui/opener;\n");
    }
    if status_bar.is_some() {
        text.push_str("\n    export horizon:ui/status-bar;\n");
    }
    text.push_str("}\n");

    // The manifest: what the component's type does not carry, as JSON.
    let mut manifest = serde_json::json!({
        "plugin": { "name": name, "title": title },
        "commands": commands.described(),
        "access": { "read": about.read, "write": about.write },
        "uses": about.uses,
        "provides": about.provides,
    });
    if let Some(opener) = &opener {
        manifest["opens"] = serde_json::json!(opener.types);
    }
    if let Some(pane) = &pane {
        let created: serde_json::Map<String, serde_json::Value> = (pane.asked.iter())
            .map(|asked| {
                let said = serde_json::json!({ "types": asked.types });
                (asked.parameter.to_string(), said)
            })
            .collect();
        manifest["pane"] = serde_json::json!({
            "commands": pane.commands.described(),
            "create": created,
        });
    }
    let manifest = manifest.to_string();
    let length = manifest.len();
    let manifest = LitByteStr::new(manifest.as_bytes(), Span::call_site());

    // Another extension's interface has its bindings made here.
    let generated: Vec<&String> = (about.uses.iter())
        .filter(|used| used.starts_with(PROVIDED))
        .collect();
    // (The boundary's own WIT is the SDK's, beside this crate.)
    let world_name = format!("horizon-plugin:{package}/plugin");
    let commands_export = (!commands.functions.is_empty()).then(|| {
        let functions = &commands.functions;
        quote! {
            impl exports::commands::Guest for HorizonPlugin {
                #(#functions)*
            }
        }
    });
    let opener_export = opener.as_ref().map(|opener| {
        let function = &opener.function;
        quote! {
            impl exports::horizon::ui::opener::Guest for HorizonPlugin {
                fn open(file: ::horizon_ui::guest::File) {
                    #function(file)
                }
            }
        }
    });
    let calls_export = (!calls.functions.is_empty()).then(|| {
        let functions = &calls.functions;
        quote! {
            impl exports::calls::Guest for HorizonPlugin {
                #(#functions)*
            }
        }
    });
    let status_bar_export = status_bar.as_ref().map(|function| {
        quote! {
            impl exports::horizon::ui::status_bar::Guest for HorizonPlugin {
                fn mount() -> u64 {
                    #function()
                }
            }
        }
    });
    let derives = pane.iter().flat_map(|pane| &pane.derives);
    let pane = pane.as_ref().map(|pane| &pane.module);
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
                    "horizon:ui/calls": ::horizon_ui::guest::bindings::horizon::ui::calls,
                    "horizon:ui/agent-program": ::horizon_ui::guest::bindings::horizon::ui::agent_program,
                    #(#generated: generate,)*
                },
                additional_derives: [#(#derives),*],
            });

            #(#kept)*

            #pane

            struct HorizonPlugin;

            #commands_export

            #opener_export

            #status_bar_export

            #calls_export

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
                } else {
                    Err(meta.error("`read` or `write`"))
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
