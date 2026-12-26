use jarvis_plugin_sdk::process;
use spotify_core::plugin::SpotifyPlugin;
use std::sync::Arc;
use std::time::Duration;

/// Дольше ядро звук не держит: оно само ждёт колонку до 3 с.
const CORE_TIMEOUT: Duration = Duration::from_secs(4);

fn start(init: process::Init, host: process::HostLink) -> Result<Box<dyn jarvis_plugin_sdk::Plugin>, String> {
    let core = Arc::new(move |method, params| {
        let host = host.clone();
        Box::pin(async move { host.call(method, params, CORE_TIMEOUT).await }) as _
    });
    Ok(Box::new(SpotifyPlugin::new(&init.settings, core)))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    process::serve_rpc(start).await
}
