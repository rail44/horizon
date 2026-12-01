//! `horizon-agent`: Horizon's agent as an ACP agent over its standard input
//! and output. The shell starts it as its child (`[agent] command`); so can
//! any ACP client. It ends when the client closes its input. Its
//! diagnostics go to standard error.

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let start = horizon_agent::Start::read(horizon_config::load(), |name| std::env::var(name).ok());
    if let Err(why) = &start.model {
        eprintln!("horizon-agent: no model to run on: {why}");
    }
    horizon_agent::serve_stdio(start).await
}
