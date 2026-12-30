use crate::error::{ApiError, ApiResult};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Arc, Mutex, MutexGuard},
};

type Flight<T> = Shared<BoxFuture<'static, ApiResult<T>>>;

/// Work that is under way in this copy of the backend. Requests that need the same thing at the same
/// time share the result, also when it fails.
pub struct Flights<K, T: Clone>(Arc<Mutex<HashMap<K, Flight<T>>>>);

impl<K, T: Clone> Clone for Flights<K, T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<K, T: Clone> Default for Flights<K, T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<K, T: Clone> Flights<K, T> {
    fn lock(&self) -> MutexGuard<'_, HashMap<K, Flight<T>>> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl<K, T> Flights<K, T>
where
    K: Clone + Eq + Hash + Send + 'static,
    T: Clone + Send + Sync + 'static,
{
    /// Joins the work for this key, or starts it. It runs to its end even when the browser goes away
    /// and the request is dropped.
    pub async fn join(
        &self,
        key: K,
        work: impl Future<Output = ApiResult<T>> + Send + 'static,
    ) -> ApiResult<T> {
        let flight = {
            let mut flights = self.lock();
            let start = || {
                let (flights, key) = (self.clone(), key.clone());
                let task = tokio::spawn(async move {
                    // Not made earlier: a runtime that is stopping drops this at once, and the
                    // lock is still held then.
                    let _landing = Landing { flights, key };
                    work.await
                });
                task.map(|result| result.unwrap_or_else(|panic| Err(ApiError::internal(panic))))
                    .boxed()
                    .shared()
            };
            flights.entry(key.clone()).or_insert_with(start).clone()
        };
        flight.await
    }
}

/// Takes the work off the list when it ends, also after a panic.
struct Landing<K: Eq + Hash, T: Clone> {
    flights: Flights<K, T>,
    key: K,
}

impl<K: Eq + Hash, T: Clone> Drop for Landing<K, T> {
    fn drop(&mut self) {
        self.flights.lock().remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn work_is_shared_and_leaves_nothing_behind() {
        let flights = Flights::<&str, u32>::default();
        let first = flights.join("a", async {
            tokio::task::yield_now().await;
            Ok(1)
        });
        let second = flights.join("a", async { Ok(2) });
        let (first, second) = tokio::join!(first, second);
        assert_eq!((first.unwrap(), second.unwrap()), (1, 1));
        assert!(flights.join("a", async { panic!("on purpose") }).await.is_err());
        assert_eq!(flights.join("a", async { Ok(3) }).await.unwrap(), 3);
        assert!(flights.lock().is_empty());
    }

    #[test]
    fn nothing_hangs_when_the_backend_stops() {
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let handle = runtime.handle().clone();
            drop(runtime);
            let _entered = handle.enter();
            let flights = Flights::default();
            let flight = flights.join("a", async { Ok(1) });
            done.send(flight.now_or_never().unwrap().is_err()).unwrap();
        });
        assert!(wait.recv_timeout(std::time::Duration::from_secs(5)).unwrap());
    }
}
