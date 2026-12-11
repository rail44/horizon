//! `horizon-agent`: Horizon's agent as an ACP agent over its standard input
//! and output. An ACP client starts it as its child, as Horizon's shell
//! does. It ends when the client closes its input. Its
//! diagnostics go to standard error.
//!
//! `horizon-agent configure` is run in a terminal instead: it sets up the
//! providers the agent's models are of (docs/provider-configuration.md).

use horizon_agent::{Home, config, configure};

fn main() -> anyhow::Result<()> {
    let var = |name: &str| std::env::var(name).ok();
    let path = config::path(var);
    let home = Home::beside(path.as_deref());
    let mut arguments = std::env::args().skip(1);
    match (arguments.next().as_deref(), arguments.next()) {
        (None, _) => {}
        (Some(configure::COMMAND), None) => {
            use std::io::IsTerminal;
            if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
                anyhow::bail!(
                    "`horizon-agent {}` asks a person: run it in a terminal",
                    configure::COMMAND
                );
            }
            let keystore = horizon_agent::keys::Keystore;
            return configure::run(&home, &keystore, &mut configure::Terminal)
                .map_err(|why| anyhow::anyhow!(why));
        }
        _ => anyhow::bail!("usage: horizon-agent [{}]", configure::COMMAND),
    }
    // The keystore is asked before the runtime starts: it waits on its own.
    let keys = horizon_agent::keys::open(&home);
    let config = config::read(path.as_deref());
    let start = horizon_agent::Start::read(&config, var, &home, keys.as_ref());
    if let Err(unreached) = &start.model {
        eprintln!("horizon-agent: no model to run on: {}", unreached.why);
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(horizon_agent::serve_stdio(start))
}
