//! Optional Unix-socket provider for the native checkpoint driver.
//! One connection per concurrently active request. No disk, DNS, connection
//! pool or blocking workers in the compiler or actor runtime.
#![cfg(unix)]
#![forbid(unsafe_code)]

use oreslang_source_rs::receive_admission_v1::checkpoint::{Key, Request, MAX_BYTES};
use std::{io, path::Path};
use tokio::{
    net::UnixStream,
    task::JoinHandle,
    time::{timeout_at, Instant},
};
use tokio_postgres::{Client, Config, NoTls, Row, Transaction};

/// The active fencing epoch can exceed the writer of the last checkpoint.
#[derive(Debug, PartialEq, Eq)]
pub struct Head {
    pub incarnation: u64,
    pub snapshot: Option<(Key, Vec<u8>)>,
}

struct Session {
    client: Client,
    pump: JoinHandle<()>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.pump.abort();
    }
}

/// A single reusable lane. Any error or cancellation during a transaction
/// retires the session so a later request cannot inherit unfinished work.
pub struct Lane(Option<Session>);

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn remaining_ms(deadline: Instant) -> io::Result<String> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(remaining.as_millis().clamp(1, i32::MAX as u128).to_string())
}

fn number(row: &Row, column: usize) -> io::Result<u64> {
    row.try_get::<_, &str>(column)
        .map_err(io::Error::other)?
        .parse()
        .map_err(|_| invalid())
}

fn decode(actor: u64, row: &Row) -> io::Result<Head> {
    let incarnation = number(row, 0)?;
    let version = number(row, 1)?;
    let writer: Option<&str> = row.try_get(2).map_err(io::Error::other)?;
    let bytes: Option<&[u8]> = row.try_get(3).map_err(io::Error::other)?;
    let snapshot = match (version, writer, bytes) {
        (0, None, None) => None,
        (1.., Some(epoch), Some(body)) if (1..=MAX_BYTES).contains(&body.len()) => {
            let writer = epoch.parse().map_err(|_| invalid())?;
            if !(1..=incarnation).contains(&writer) {
                return Err(invalid());
            }
            Some((
                Key {
                    actor,
                    incarnation: writer,
                    version,
                },
                body.to_vec(),
            ))
        }
        _ => return Err(invalid()),
    };
    Ok(Head {
        incarnation,
        snapshot,
    })
}

// A deadline also limits a lock wait at the server if the client disappears.
// Never acknowledge an unlogged destination or asynchronous local commit.
async fn checked_transaction(
    client: &mut Client,
    deadline: Instant,
) -> io::Result<Transaction<'_>> {
    let tx = client.transaction().await.map_err(io::Error::other)?;
    let limit = remaining_ms(deadline)?;
    tx.query_one(
        "SELECT set_config('statement_timeout', $1, true)
         FROM pg_class WHERE oid = 'atto_checkpoint.head'::regclass
         AND relkind = 'r' AND relpersistence = 'p'
         AND current_setting('fsync') = 'on'
         AND current_setting('full_page_writes') = 'on'
         AND current_setting('synchronous_commit') = 'on'",
        &[&limit],
    )
    .await
    .map_err(io::Error::other)?;
    Ok(tx)
}

impl Lane {
    /// Use an administrator-selected Unix socket with local peer authentication.
    /// No default OS user lookup, resolver, password file or network fallback.
    pub async fn connect(
        socket: &Path,
        user: &str,
        database: &str,
        deadline: Instant,
    ) -> io::Result<Self> {
        remaining_ms(deadline)?;
        timeout_at(deadline, async {
            let stream = UnixStream::connect(socket).await?;
            let (client, connection) = Config::new()
                .user(user)
                .dbname(database)
                .options("-csearch_path=pg_catalog -csynchronous_commit=on")
                .connect_raw(stream, NoTls)
                .await
                .map_err(io::Error::other)?;
            let pump = tokio::spawn(async move {
                let _ = connection.await;
            });
            Ok(Self(Some(Session { client, pump })))
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
    }

    async fn run<T>(
        &mut self,
        deadline: Instant,
        op: impl AsyncFnOnce(&mut Client) -> io::Result<T>,
    ) -> io::Result<T> {
        remaining_ms(deadline)?;
        let mut session = self.0.take().ok_or(io::ErrorKind::NotConnected)?;
        let result = timeout_at(deadline, op(&mut session.client))
            .await
            .map_err(|_| io::ErrorKind::TimedOut)??;
        self.0 = Some(session);
        Ok(result)
    }

    /// Atomically provision (expected = 0) or fence the previous incarnation.
    /// The returned bytes and writer key belong to the same locked row.
    pub async fn activate(
        &mut self,
        actor: u64,
        expected: u64,
        deadline: Instant,
    ) -> io::Result<Head> {
        let next = expected.checked_add(1).ok_or(io::ErrorKind::InvalidInput)?;
        self.run(deadline, async |client| {
            let tx = checked_transaction(client, deadline).await?;
            let id = actor.to_string();
            let row = if expected == 0 {
                tx.query_one(
                    "INSERT INTO atto_checkpoint.head (actor, incarnation)
                     VALUES ($1::text::numeric, 1)
                     RETURNING incarnation::text, version::text, writer::text, body",
                    &[&id],
                )
                .await
            } else {
                tx.query_one(
                    "UPDATE atto_checkpoint.head SET incarnation = incarnation + 1
                     WHERE actor = $1::text::numeric AND incarnation = $2::text::numeric
                     RETURNING incarnation::text, version::text, writer::text, body",
                    &[&id, &expected.to_string()],
                )
                .await
            }
            .map_err(io::Error::other)?;
            let head = decode(actor, &row)?;
            if head.incarnation != next {
                return Err(invalid());
            }
            tx.commit().await.map_err(io::Error::other)?;
            Ok(head)
        })
        .await
    }

    /// Read for supervisor reconciliation only. This operation confers no lease.
    pub async fn inspect(&mut self, actor: u64, deadline: Instant) -> io::Result<Option<Head>> {
        self.run(deadline, async |client| {
            let row = client
                .query_opt(
                    "SELECT incarnation::text, version::text, writer::text, body
                 FROM atto_checkpoint.head WHERE actor = $1::text::numeric",
                    &[&actor.to_string()],
                )
                .await
                .map_err(io::Error::other)?;
            row.as_ref().map(|r| decode(actor, r)).transpose()
        })
        .await
    }

    /// The supervisor observes the outcome even if the original waiter disappeared.
    /// On any failure, fence and reconcile the actor before accepting more work.
    pub async fn publish(&mut self, request: Request, deadline: Instant) -> io::Result<Key> {
        let key = request.key();
        let confirmed = self
            .run(deadline, async |client| {
                let tx = checked_transaction(client, deadline).await?;
                let row = tx
                    .query_one(
                        "UPDATE atto_checkpoint.head
                 SET version = version + 1, writer = incarnation, body = $4
                 WHERE actor = $1::text::numeric AND incarnation = $2::text::numeric
                   AND version + 1 = $3::text::numeric
                 RETURNING actor::text, writer::text, version::text",
                        &[
                            &key.actor.to_string(),
                            &key.incarnation.to_string(),
                            &key.version.to_string(),
                            &request.bytes(),
                        ],
                    )
                    .await
                    .map_err(io::Error::other)?;
                let written = Key {
                    actor: number(&row, 0)?,
                    incarnation: number(&row, 1)?,
                    version: number(&row, 2)?,
                };
                if written != key {
                    return Err(invalid());
                }
                tx.commit().await.map_err(io::Error::other)?;
                Ok(written)
            })
            .await;
        request.complete(confirmed.as_ref().copied().map_err(|e| e.kind().into()));
        confirmed
    }
}

#[cfg(test)]
mod qualification;
