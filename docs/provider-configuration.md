# Provider and model configuration

`config.example.toml` describes the keys as the agent reads them:
`[[providers]]` entries (endpoints and credentials) and the top-level
`default_model`, `small_model` and `decision_model` pairs that name a
model of one. How the agent reaches a provider and switches models is
`docs/agent-oikit-runtime-design.md`, "実行時の切り替え". This document
keeps what a refused file is told to read: the forms that were removed.

## Removed forms

The old `[provider]` table is rejected: startup warns and takes the
defaults, and a reload refuses the file and keeps the settings accepted
before. Rewrite it as a `[[providers]]` entry plus a `default_model`
pair:

```toml
default_model = { provider = "chat", model = "<model id>" }

[[providers]]
name = "chat"
base_url = "https://your-openai-compatible-endpoint/v1"
api_key_env = "CHAT_API_KEY"
```

An entry's `kind` (`"openai-compatible"` / `"anthropic"`) was replaced by
`vendor`. A file whose entry still writes it is refused whole, rather
than read as OpenAI's vendor (which would send an Anthropic key to
OpenAI): `kind = "anthropic"` becomes `vendor = "anthropic"`;
`kind = "openai-compatible"` (or no `kind`) becomes `vendor = "ollama"`
for Ollama, else `vendor = "openai"` (the default) with the entry's
`base_url`.

The top-level `default_provider` and `auxiliary_provider` keys and the
entry-level `default_model` key are no longer read: like any other
unrecognized key they are warned about as a probable typo and ignored.
