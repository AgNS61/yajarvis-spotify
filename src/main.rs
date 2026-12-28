use jarvis_plugin_sdk::process;
use spotify_core::plugin::SpotifyPlugin;

fn start(init: process::Init, core: process::HostLink) -> Result<Box<dyn jarvis_plugin_sdk::Plugin>, String> {
    Ok(Box::new(SpotifyPlugin::new(&init.settings, Some(core))))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    process::serve_rpc(start).await?;
    // Чтение stdin висит в отдельном потоке, и без этого процесс ждал бы, пока ядро его добьёт.
    std::process::exit(0)
}
