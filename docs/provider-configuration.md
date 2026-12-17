# Provider and model configuration

`rad-agent` is configured apart from Horizon, in a directory of its
own: `$XDG_CONFIG_HOME/rad-agent/` (else `~/.config/rad-agent/`),
or the directory of the file `RAD_AGENT_CONFIG` names.

- `config.toml` there is written by hand (`agent/config.example.toml`). It
  names which models run, by its top-level `default_model`, `small_model`
  and `decision_model` pairs, and holds the agent's other settings.
- The providers those pairs name are set up by `rad-agent configure`,
  which writes beside it.

How the agent reaches a provider and switches models is
`docs/agent-oikit-runtime-design.md`, "実行時の切り替え".

## `rad-agent configure`

Run in a terminal, it lists what there is to set up, with what is set up
first, and asks until `Done`:

- A **built-in provider** is turned on by picking it and typing its key.
  The built-in providers are oi-kit's declared providers
  (`oi-kit-providers`' `declarative/definitions/`, each named here by its
  definition's file: `deepseek`, `groq`, `ollama_cloud`, ...), and three
  this agent declares beside them: `openai` (reached by oi-kit's own
  provider of OpenAI), `anthropic` and `ollama` (a local Ollama, which
  takes no key). A definition that is placed by an environment variable
  it has no default for is left out. oi-kit's providers of Google,
  OpenRouter, Azure, Databricks and Snowflake are not carried over.
- **Add an endpoint** asks for a name, the base URL an OpenAI client is
  given (`https://api.deepinfra.com/v1/openai`), and a key, for an
  endpoint that speaks OpenAI's chat-completions wire and is not built
  in. A key left empty is an endpoint reached without one.
- **Add a decision endpoint** asks for a name, a host and a key, for
  `decision_model`. System One's route is asked at `v1/systemone` under
  the host (`https://api.liquid.ai/decisions`, `https://ollama.com`,
  `https://api.deepinfra.com`), by oi-kit's client of it.
- A **key one of the agent's parts takes** is stored by picking it. The
  part says which it takes (`agent/src/assembly.rs`, `keys`); `web_search`
  takes Exa's.

Picking something that is set up stores a new key for it or removes it.

The agent reads what is set up when its process starts, and again when
its files change ("When the files are read"). A session whose
provider has no key stored ends its turn at once with ACP's
"authentication required" error, saying to run `rad-agent configure`.
To an ACP
client that says it runs an agent's login in a terminal
(`capabilities.auth.terminal`), the agent names this command as its one
authentication method, of type `terminal`, with the argument
`configure`.

## When the files are read

The agent reads `config.toml`, `providers.toml`, the files of `providers/`
and, where the keys are kept in a file, `keys.toml` when its process
starts, and again when any of them changed: before a session is made,
resumed or asked its options (`session/new`, `session/resume`,
`session/options`), and at the start of every turn (a `task` child's
turns too). The check is the files' metadata; a file that appeared or is
gone is a change too. Only when something changed is everything read
again. There is no file watcher.

What is read is one value, replaced whole: the model pairs, the providers
and their keys, the decision model and the settings a session has with it,
the search key and what the tools are given, grants, `trusted_projects`,
`[context]` and `[sandbox]`. The sessions directory and the environment
stay as they were at the start. A turn that is running keeps what it
started with through all its steps; the next turn has the new settings,
grants and sandbox runtime, and keeps the versions of the files the
session read, its root and its temporary directory; what a person allowed
in the session stays. A session that has not switched models goes by
`default_model`, so it moves to a new default with its next turn; one that
switched keeps its model while it is reached. After a change the model
list is fetched again, and the sessions that are open are sent their
options again (`config_option_update`) when they differ from what they
were.

A changed file that cannot be read or does not parse leaves everything as
it was: no part of the change is taken, and each session whose turn
starts then is told once of the change, with a warning `notice` that
names the file and the error and says that the settings from before are
used. Once the file is right again, it is read as any change. A file that
parses is used, with what it gets wrong said on standard error as at the
start; one that names no usable model is a change like any other, and the
turn ends saying why. At the process's own start a broken file leaves what
it held at its default, as before.

A key kept in the operating system's keystore changes no file, so
`rad-agent configure` writes `providers.toml` again whenever it stored or
removed a key there; the keystore is not polled. A keystore that does not
answer a key a reading asks for (it is locked, or not reached) holds the
reading back only when taking it would lose a key the settings in use
have: when the reading in use was read with a key of that name. Then
everything stays as it was, what it says is tried again at the next check
(a keystore unlocked later changes no file), and a session is told of it
once while the same change keeps failing. A key the settings in use did
not have is no loss: the reading is taken as at the start, with that
provider or the search going without its key, and is not tried again
until a file changes.

## What it writes

Beside `config.toml`:

- `providers.toml`: the built-in providers that are turned on, in the
  order the model picker lists them (after the endpoints that are not
  built in), the decision endpoints, and `keys = "file"` where the keys
  are kept in a file ("Keys").

  ```toml
  enabled = ["deepseek", "openai"]

  [decisions.liquid]
  host = "https://api.liquid.ai/decisions"
  ```

- `providers/<name>.json`: an endpoint that is not built in, in oi-kit's
  own form for a declared provider (`DeclarativeProviderConfig`), which a
  definition of oi-kit's can be copied into too. A file named as a
  built-in provider is that provider.

A model pair names a provider by its name here: `default_model =
{ provider = "deepseek", model = "deepseek-flash" }`, `decision_model =
{ provider = "liquid", model = "d1.3-ultra" }`.

## Keys

A key is kept in the operating system's keystore (the Secret Service on
Linux, the Keychain on macOS), under the service `horizon` and the name
of what it is the key of: a provider's name, a decision endpoint's name,
or a part's name and its key's (`web_search.exa`). A provider and a
decision endpoint of one name share one key, and removing one of them
leaves it. No key is read from the environment.

Where the keystore is not reached (a machine reached over SSH, a
container), `rad-agent configure` says so when it is given a key, and
asks whether a file keeps the keys instead. Once a person says so,
`providers.toml` records it (`keys = "file"`), and every key is read from
and written to `keys.toml` beside it, a TOML file of `name = "key"` lines
that only its owner reads (mode 0600). Nothing falls back to the file
unasked.

## Removed forms

Horizon's `config.toml` no longer holds anything of the agent's:
`default_model`, `small_model`, `decision_model`, `[context]`,
`[sandbox]`, `[[grants.project]]` and `trusted_projects` are the agent's
`config.toml`'s, with the same keys, and are warned about and ignored
where Horizon's still has them.

Its `[[providers]]` entries (`name`, `vendor`, `base_url`, `api_key_env`,
`decision_url`) and the older `[provider]` table are read by neither.
What an entry said is set up again with `rad-agent configure`:

- an entry of `vendor = "openai"` with no `base_url` is the built-in
  `openai`; one of `vendor = "ollama"` with no `base_url`, the built-in
  `ollama`;
- an entry with a `base_url` is an endpoint of that base URL, or the
  built-in provider of that service where there is one;
- an entry's `decision_url` is a decision endpoint whose host is the URL
  without its `v1/systemone`;
- the key its `api_key_env` named a variable of is typed into it.
