//! `lighthoused`: the Lighthouse daemon in a console. See the library's docs for the options.

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,enigo=warn".into()),
        )
        .init();
    lighthoused::daemon(lighthoused::parse_args(), std::future::pending()).await
}
