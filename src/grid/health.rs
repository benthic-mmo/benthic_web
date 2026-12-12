use actix_web::{HttpResponse, web};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

#[derive(Clone)]
pub struct GridStatus {
    available: Arc<AtomicBool>,
}

impl GridStatus {
    pub fn new(available: bool) -> Self {
        Self {
            available: Arc::new(AtomicBool::new(available)),
        }
    }

    pub fn is_available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    pub fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::Relaxed);
    }
}

/// Checks whether the ROBUST instance is reachable.
pub async fn check_grid_reachable(
    client: &reqwest::Client,
    grid_url: &str,
) -> Result<(), String> {
    let url = format!("{}/accounts", grid_url.trim_end_matches('/'));

    client
        .get(&url)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map(|_| ())
        .map_err(|e| format!("ROBUST at {} is unreachable: {}", grid_url, e))
}

/// HTTP health endpoint.
pub async fn health(
    client: web::Data<reqwest::Client>,
    grid_url: web::Data<String>,
) -> HttpResponse {
    let url = format!("{}/accounts", grid_url.as_str());

    match client.get(&url).send().await {
        Ok(_) => HttpResponse::Ok().body("ok"),
        Err(e) => {
            log::error!("health: ROBUST unreachable: {e}");
            HttpResponse::ServiceUnavailable().body("grid unreachable")
        }
    }
}

/// Periodically checks grid availability and updates GridStatus.
pub fn start_grid_monitor(
    client: reqwest::Client,
    grid_url: String,
    status: GridStatus,
) {
    actix_web::rt::spawn(async move {
        let mut interval = actix_web::rt::time::interval(Duration::from_secs(10));

        loop {
            interval.tick().await;

            let available = check_grid_reachable(&client, &grid_url)
                .await
                .is_ok();

            let previous = status.is_available();

            if available != previous {
                if available {
                    log::info!("OpenSim is reachable again. Website restored.");
                } else {
                    log::warn!(
                        "OpenSim became unreachable. Website entering maintenance mode."
                    );
                }
            }

            status.set_available(available);
        }
    });
}
