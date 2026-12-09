//! `horizon-agent`: Horizon's agent as an ACP agent over its standard input
//! and output. The shell starts it as its child (`[agent] command`); so can
//! any ACP client. It ends when the client closes its input. Its
//! diagnostics go to standard error.
//!
//! `horizon-agent login` is run in a terminal instead: it sets up the
//! providers the agent's models are of (docs/provider-configuration.md).

use horizon_agent::{Home, login};

fn main() -> anyhow::Result<()> {
    let var = |name: &str| std::env::var(name).ok();
    let home = Home::beside(horizon_config::resolved_path().as_deref());
    let keys = horizon_agent::keys::open(var);
    let mut arguments = std::env::args().skip(1);
    match (arguments.next().as_deref(), arguments.next()) {
        (None, _) => {}
        (Some(login::COMMAND), None) => {
            use std::io::IsTerminal;
            if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
                anyhow::bail!(
                    "`horizon-agent {}` asks a person: run it in a terminal",
                    login::COMMAND
                );
            }
            return login::run(&home, keys.as_ref(), &mut login::Terminal)
                .map_err(|why| anyhow::anyhow!(why));
        }
        _ => anyhow::bail!("usage: horizon-agent [{}]", login::COMMAND),
    }
    // The keystore is asked before the runtime starts: it waits on its own.
    let start = horizon_agent::Start::read(horizon_config::load(), var, &home, keys.as_ref());
    if let Err(unreached) = &start.model {
        eprintln!("horizon-agent: no model to run on: {}", unreached.why);
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(horizon_agent::serve_stdio(start))
}
