use crate::config::LaunchOptions;
use std::sync::Arc;
use tether_core::adapters::{AdapterHub, WindowFocuser};
use tether_core::handoff::{
    FixedEnvironmentMonitor, HandoffExecutor, NoopNotificationDispatcher, NoopUrlOpener,
};
use tether_core::ipc::{HubService, IpcServer};
use tether_core::storage::TetherStore;

pub fn run_headless(options: LaunchOptions) -> u8 {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Tether headless runtime failed: {e}");
            return 1;
        }
    };

    rt.block_on(async move {
        let store = match TetherStore::open(options.db_path.as_deref()) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Tether headless startup failed: {e}");
                return 1;
            }
        };

        let adapter_hub = Arc::new(AdapterHub::default());
        let focuser = Arc::new(WindowFocuser::new(Arc::clone(&adapter_hub)));
        let executor = Arc::new(HandoffExecutor::new(
            Arc::new(NoopNotificationDispatcher),
            Arc::new(NoopUrlOpener),
            focuser.clone(),
            Arc::new(FixedEnvironmentMonitor::default()),
        ));
        let hub = HubService::new(store.clone(), executor, adapter_hub, Some(focuser));

        // Register SIGTERM / SIGINT synchronously BEFORE binding the IPC socket so
        // an immediate SIGTERM after the socket appears is always caught cleanly.
        #[cfg(unix)]
        let (mut sigterm, mut sigint) = (
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok(),
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).ok(),
        );

        let hub_for_ipc = Arc::clone(&hub);
        let server = IpcServer::new(
            options.socket_path.as_deref(),
            Arc::new(move |req| {
                let h = Arc::clone(&hub_for_ipc);
                Box::pin(async move { h.handle(req).await })
            }),
        );
        if let Err(e) = server.start() {
            eprintln!("Tether headless startup failed: {e}");
            return 1;
        }

        let hub_for_init = Arc::clone(&hub);
        tokio::spawn(async move {
            if store.list_targets(None).is_ok_and(|t| t.is_empty()) {
                let _ = hub_for_init.import_targets(None, None, true, None).await;
            }
            hub_for_init.start_wild_session_polling(2.0);
        });

        #[cfg(unix)]
        tokio::select! {
            _ = async {
                if let Some(ref mut s) = sigint {
                    s.recv().await;
                } else {
                    let _ = tokio::signal::ctrl_c().await;
                }
            } => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }

        hub.stop_wild_session_polling();
        hub.drain_pending_handoffs().await;
        server.stop();
        0
    })
}
