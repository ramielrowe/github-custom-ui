//! Keeps the latest values, in the memory of the backend or in Redis. Losing them does no harm.

use super::{Attempt, Update};
use crate::{
    api::live_data::LiveValue,
    database::Database,
    error::{ApiError, ApiResult, ErrorCode},
};
use chrono::{DateTime, Utc};
use moka::{ops::compute::Op, policy::EvictionPolicy, sync::Cache};
use redis::{
    Script,
    aio::{ConnectionManager, ConnectionManagerConfig},
};
use serde_json::value::RawValue;
use std::{collections::BTreeMap, sync::Arc, time::Duration};

/// Since the last update of the attempt.
const FORGET_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// What one attempt of a run can keep, in bytes. It goes to each open page again and again.
const MOST_EACH: usize = 256 * 1024;

/// What one value needs besides its texts, roughly.
const EXTRA: usize = 100;

/// For all runs together, in bytes. The runs without updates for the longest time go first. Redis has its
/// own setting for this.
const MOST: u64 = 64 * 1024 * 1024;

/// By the job's ID and the name.
type Values = BTreeMap<(u64, String), (DateTime<Utc>, Arc<RawValue>)>;

/// Adds and removes values, if the attempt does not get too large. The values are in one hash, with fields
/// such as `7:tests`. The field `size` says how much they need.
const WRITE: &str = r"
local key, extra = KEYS[1], tonumber(ARGV[3])
local before = tonumber(redis.call('HGET', key, 'size') or '0')
local size = before
for i = 4, #ARGV, 2 do
  local old = redis.call('HSTRLEN', key, ARGV[i])
  if old > 0 then size = size - #ARGV[i] - old - extra end
  if ARGV[i + 1] ~= '' then size = size + #ARGV[i] + #ARGV[i + 1] + extra end
end
if size > tonumber(ARGV[2]) and size > before then return 0 end
for i = 4, #ARGV, 2 do
  if ARGV[i + 1] == '' then
    redis.call('HDEL', key, ARGV[i])
  else
    redis.call('HSET', key, ARGV[i], ARGV[i + 1])
  end
end
redis.call('HSET', key, 'size', size)
redis.call('EXPIRE', key, ARGV[1])
return 1
";

#[derive(Clone)]
pub enum Store {
    /// For one copy of the backend.
    Memory(Cache<Attempt, Arc<Values>>),
    Redis(ConnectionManager),
    /// Several copies of the backend can run, and each would know only a part.
    Off,
}

fn size(values: &Values) -> usize {
    values.iter().map(|((_, name), (_, value))| name.len() + value.get().len() + EXTRA).sum()
}

fn too_large() -> ApiError {
    let message = format!("The run has more than {MOST_EACH} bytes of live data");
    ApiError::new(ErrorCode::TooLarge, message)
}

fn key(attempt: Attempt) -> String {
    let Attempt { repo_id, run_id, attempt } = attempt;
    format!("custom-ui:live-data:{repo_id}:{run_id}:{attempt}")
}

/// Reads one field of the hash. The value has the time in milliseconds before it.
fn read_field(field: &str, text: &str) -> Option<LiveValue> {
    let (job_id, name) = field.split_once(':')?;
    let (updated_at, value) = text.split_once(':')?;
    Some(LiveValue {
        job_id: job_id.parse().ok()?,
        name: name.to_owned(),
        value: RawValue::from_string(value.to_owned()).ok()?.into(),
        updated_at: DateTime::from_timestamp_millis(updated_at.parse().ok()?)?,
    })
}

impl Store {
    pub fn new(database: &Database, redis: Option<&redis::Client>) -> Self {
        if let Some(client) = redis {
            // Two libraries for encryption are built in, and Redis does not choose between them. This fails
            // when there already is a choice.
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
            // Neither a job nor a page should wait long for this.
            let config = ConnectionManagerConfig::new()
                .set_number_of_retries(1)
                .set_connection_timeout(Some(Duration::from_secs(2)))
                .set_response_timeout(Some(Duration::from_secs(2)));
            let manager = client.get_connection_manager_lazy(config);
            return Self::Redis(manager.expect("the settings are good"));
        }
        match database {
            Database::Sqlite(_) => Self::Memory(
                Cache::builder()
                    .max_capacity(MOST)
                    .weigher(|_, values: &Arc<Values>| {
                        u32::try_from(size(values) + EXTRA).unwrap_or(u32::MAX)
                    })
                    // The standard policy can refuse new runs when the cache is full.
                    .eviction_policy(EvictionPolicy::lru())
                    .time_to_live(FORGET_AFTER)
                    .build(),
            ),
            Database::Postgres(_) => Self::Off,
        }
    }

    /// Whether anything can be published.
    pub fn check(&self) -> ApiResult<()> {
        match self {
            Self::Off => Err(ApiError::new(
                ErrorCode::NotImplemented,
                "Live data is off. With PostgreSQL, it needs REDIS_URL on the server",
            )),
            _ => Ok(()),
        }
    }

    pub async fn write(&self, attempt: Attempt, job: u64, update: Update) -> ApiResult<()> {
        self.check()?;
        let now = Utc::now();
        match self {
            Self::Off => Ok(()),
            Self::Memory(cache) => {
                let mut fits = true;
                cache.entry(attempt).and_compute_with(|entry| {
                    let old = entry.map(|entry| entry.into_value()).unwrap_or_default();
                    let mut values = Values::clone(&old);
                    for (name, value) in update {
                        match value {
                            Some(value) => values.insert((job, name), (now, value.into())),
                            None => values.remove(&(job, name)),
                        };
                    }
                    let new_size = size(&values);
                    fits = new_size <= MOST_EACH || new_size <= size(&old);
                    if fits { Op::Put(Arc::new(values)) } else { Op::Nop }
                });
                if fits { Ok(()) } else { Err(too_large()) }
            }
            Self::Redis(connection) => {
                let script = Script::new(WRITE);
                let mut call = script.key(key(attempt));
                call.arg(FORGET_AFTER.as_secs()).arg(MOST_EACH).arg(EXTRA);
                for (name, value) in update {
                    let value = value.map(|value| format!("{}:{value}", now.timestamp_millis()));
                    call.arg(format!("{job}:{name}")).arg(value.unwrap_or_default());
                }
                let written: bool =
                    call.invoke_async(&mut connection.clone()).await.map_err(ApiError::internal)?;
                if written { Ok(()) } else { Err(too_large()) }
            }
        }
    }

    /// Everything that the jobs of an attempt published, by job and name.
    pub async fn read(&self, attempt: Attempt) -> ApiResult<Vec<LiveValue>> {
        match self {
            // Nothing can have been published.
            Self::Off => Ok(Vec::new()),
            Self::Memory(cache) => {
                let values = cache.get(&attempt).unwrap_or_default();
                let items = values.iter().map(|((job_id, name), (updated_at, value))| LiveValue {
                    job_id: *job_id,
                    name: name.clone(),
                    value: value.clone(),
                    updated_at: *updated_at,
                });
                Ok(items.collect())
            }
            Self::Redis(connection) => {
                let fields: BTreeMap<String, String> = redis::cmd("HGETALL")
                    .arg(key(attempt))
                    .query_async(&mut connection.clone())
                    .await
                    .map_err(ApiError::internal)?;
                let items = fields.iter().filter_map(|(field, text)| read_field(field, text));
                let mut items: Vec<_> = items.collect();
                items.sort_by(|a, b| (a.job_id, &a.name).cmp(&(b.job_id, &b.name)));
                Ok(items)
            }
        }
    }
}
