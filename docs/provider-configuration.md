# Provider and model configuration

The agent's models are of providers that `horizon-agent configure` sets up.
`config.toml` names which of their models run: its top-level
`default_model`, `small_model` and `decision_model` pairs
(`config.example.toml`). How the agent reaches a provider and switches
models is `docs/agent-oikit-runtime-design.md`, "実行時の切り替え".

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
- **Exa** takes the key `web_search` uses.

Picking something that is set up stores a new key for it or removes it.

The agent reads what is set up when its process starts. A session whose
provider has no key stored ends its turn at once with ACP's
"authentication required" error, saying to run it. To an ACP
client that says it runs an agent's login in a terminal
(`capabilities.auth.terminal`), the agent names this command as its one
authentication method, of type `terminal`, with the argument
`configure`.

## What it writes

Beside `config.toml` (its directory, wherever `HORIZON_CONFIG` puts it):

- `providers.toml`: the built-in providers that are turned on, in the
  order the model picker lists them (after the endpoints that are not
  built in), and the decision endpoints.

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
`exa`. A provider and a decision endpoint of one name share one key, and
removing one of them leaves it. No key is read from the environment or
from a file of Horizon's.

`HORIZON_AGENT_KEYS` names a TOML file of `name = "key"` lines that
stands in for the keystore, for a test's process and a machine without
one.

## Removed forms

`config.toml`'s `[[providers]]` entries (`name`, `vendor`, `base_url`,
`api_key_env`, `decision_url`) and the older `[provider]` table are no
longer read: like any other unrecognized key they are warned about and
ignored. What an entry said is set up again with `horizon-agent configure`:

- an entry of `vendor = "openai"` with no `base_url` is the built-in
  `openai`; one of `vendor = "ollama"` with no `base_url`, the built-in
  `ollama`;
- an entry with a `base_url` is an endpoint of that base URL, or the
  built-in provider of that service where there is one;
- an entry's `decision_url` is a decision endpoint whose host is the URL
  without its `v1/systemone`;
- the key its `api_key_env` named a variable of is typed into it.
