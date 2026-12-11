# Provider and model configuration

`horizon-agent` is configured apart from Horizon, in a directory of its
own: `$XDG_CONFIG_HOME/horizon-agent/` (else `~/.config/horizon-agent/`),
or the directory of the file `HORIZON_AGENT_CONFIG` names.

- `config.toml` there is written by hand (`agent/config.example.toml`). It
  names which models run, by its top-level `default_model`, `small_model`
  and `decision_model` pairs, and holds the agent's other settings.
- The providers those pairs name are set up by `horizon-agent configure`,
  which writes beside it.

How the agent reaches a provider and switches models is
`docs/agent-oikit-runtime-design.md`, "実行時の切り替え".

## `horizon-agent configure`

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

The agent reads what is set up when its process starts. A session whose
provider has no key stored ends its turn at once with ACP's
"authentication required" error, saying to run it. To an ACP
client that says it runs an agent's login in a terminal
(`capabilities.auth.terminal`), the agent names this command as its one
authentication method, of type `terminal`, with the argument
`configure`.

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
container), `horizon-agent configure` says so when it is given a key, and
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
What an entry said is set up again with `horizon-agent configure`:

- an entry of `vendor = "openai"` with no `base_url` is the built-in
  `openai`; one of `vendor = "ollama"` with no `base_url`, the built-in
  `ollama`;
- an entry with a `base_url` is an endpoint of that base URL, or the
  built-in provider of that service where there is one;
- an entry's `decision_url` is a decision endpoint whose host is the URL
  without its `v1/systemone`;
- the key its `api_key_env` named a variable of is typed into it.
