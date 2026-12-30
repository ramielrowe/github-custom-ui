use crate::{
    Simulator,
    state::{Delivery, State},
};
use hmac::{Hmac, KeyInit, Mac};
use reqwest::redirect::Policy;
use serde_json::{Value, json};
use sha2::Sha256;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

/// The first delivery ID. JavaScript numbers stop being exact at this size.
const FIRST_DELIVERY_ID: u64 = 9_007_199_254_740_993;

pub enum Message {
    Send(u64),
    /// Answers once everything before it was sent.
    Flush(oneshot::Sender<()>),
}

impl Simulator {
    /// Waits until every webhook so far has an answer.
    pub async fn webhooks_sent(&self) {
        let (done, wait) = oneshot::channel();
        if self.webhooks.send(Message::Flush(done)).is_ok() {
            let _ = wait.await;
        }
    }

    /// Every webhook so far, oldest first.
    pub fn deliveries(&self) -> Vec<Delivery> {
        self.with(|state| state.deliveries.clone())
    }
}

/// Sends webhooks one at a time, so tests see them in order. GitHub does not promise an order.
pub fn spawn_sender(state: Arc<Mutex<State>>) -> mpsc::UnboundedSender<Message> {
    let (sender, mut receiver) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(10))
            .build();
        let client = client.expect("an HTTP client");
        while let Some(message) = receiver.recv().await {
            match message {
                Message::Send(id) => send(&client, &state, id).await,
                Message::Flush(done) => drop(done.send(())),
            }
        }
    });
    sender
}

async fn send(client: &reqwest::Client, state: &Mutex<State>, id: u64) {
    let lock = || state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let (delivery, webhook) = {
        let state = lock();
        let delivery = state.delivery(id).expect("the delivery exists").clone();
        let webhook = state.apps[&delivery.app].webhook.clone();
        (delivery, webhook)
    };
    let mut request = client
        .post(&webhook.url)
        .header("content-type", "application/json")
        .header("user-agent", "GitHub-Hookshot/simulated")
        .header("x-github-event", &delivery.event)
        .header("x-github-delivery", &delivery.guid)
        .header("x-github-hook-installation-target-type", "integration")
        .header("x-github-hook-installation-target-id", delivery.app);
    if !webhook.secret.is_empty() {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(webhook.secret.as_bytes()).expect("any length works");
        mac.update(delivery.payload.as_bytes());
        let signature = hex::encode(mac.finalize().into_bytes());
        request = request.header("x-hub-signature-256", format!("sha256={signature}"));
    }
    // GitHub records a receiver that cannot be reached, and does not try again.
    let status =
        request.body(delivery.payload).send().await.map_or(502, |answer| answer.status().as_u16());
    lock().delivery_mut(id).expect("the delivery exists").status_code = status;
}

impl State {
    pub fn delivery(&self, id: u64) -> Option<&Delivery> {
        self.deliveries.iter().find(|delivery| delivery.id == id)
    }

    fn delivery_mut(&mut self, id: u64) -> Option<&mut Delivery> {
        self.deliveries.iter_mut().find(|delivery| delivery.id == id)
    }

    /// Sends a repo's event to every app that asked for it and is installed there.
    pub fn send_event(&mut self, repo: &str, event: &str, action: &str, data: Value) {
        let apps: Vec<_> = self
            .apps
            .values()
            .filter(|app| app.reaches(repo) && app.receives(event))
            .map(|app| (app.id, app.installation.as_ref().map(|installation| installation.id)))
            .collect();
        for (app, installation) in apps {
            let mut payload = data.clone();
            payload["repository"] = self.repo_json(self.repo(repo), None);
            payload["organization"] = self.org_json();
            payload["installation"] = json!({ "id": installation });
            self.send_to_app(app, event, action, payload);
        }
    }

    pub fn send_to_app(&mut self, app: u64, event: &str, action: &str, mut payload: Value) {
        if !self.apps[&app].webhook.active {
            return;
        }
        payload["action"] = json!(action);
        self.queue_delivery(Delivery {
            id: 0,
            guid: Uuid::new_v4().to_string(),
            app,
            event: event.to_owned(),
            action: action.to_owned(),
            delivered_at: self.now(),
            redelivery: false,
            status_code: 0,
            payload: payload.to_string(),
        });
    }

    /// Sends the same webhook again. Gives false when there is no such delivery.
    pub fn redeliver(&mut self, app: u64, id: u64) -> bool {
        let Some(delivery) = self.delivery(id).filter(|delivery| delivery.app == app).cloned()
        else {
            return false;
        };
        let delivered_at = self.now();
        self.queue_delivery(Delivery {
            delivered_at,
            redelivery: true,
            status_code: 0,
            ..delivery
        });
        true
    }

    fn queue_delivery(&mut self, delivery: Delivery) {
        let id = FIRST_DELIVERY_ID + self.deliveries.len() as u64;
        self.deliveries.push(Delivery { id, ..delivery });
        self.outbox.push(id);
    }
}
