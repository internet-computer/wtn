//! Caches the WaterNeuron event log from mainnet as raw candid replies, one file per page.
//!
//! The log is append-only, so full pages are kept and only the tail is fetched again. The events
//! stay undecoded here. The replay test in `water_neuron` decodes them with the canister's own types.
//!
//! Usage: mainnet_events <directory>

use candid::{CandidType, Decode, Encode, Principal, Reserved};
use ic_agent::{Agent, identity::AnonymousIdentity};
use serde::Deserialize;
use std::path::{Path, PathBuf};

const IC_URL: &str = "https://icp-api.io";
const WATER_NEURON: &str = "tsbvt-pyaaa-aaaar-qafva-cai";
/// `MAX_EVENTS_PER_QUERY` in `water_neuron/src/state/event.rs`.
const PAGE_EVENTS: u64 = 2_000;
/// Far above the log's size, so only a misbehaving endpoint reaches it.
const PAGES_MAX: u64 = 10_000;

#[derive(CandidType)]
struct GetEventsArg {
    start: u64,
    length: u64,
}

#[derive(CandidType, Deserialize)]
struct GetEventsPage {
    events: Vec<Reserved>,
    total_event_count: u64,
}

fn page_path(directory: &Path, page_index: u64) -> PathBuf {
    directory.join(format!("page_{page_index:06}.candid"))
}

fn tail_path(directory: &Path) -> PathBuf {
    directory.join("tail.candid")
}

/// Writes through a temporary file, so an interrupted run never leaves a truncated page behind.
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let path_temporary = path.with_extension("partial");
    std::fs::write(&path_temporary, bytes)
        .map_err(|error| format!("{}: {error}", path_temporary.display()))?;
    std::fs::rename(&path_temporary, path).map_err(|error| format!("{}: {error}", path.display()))
}

async fn fetch_page(agent: &Agent, page_index: u64) -> Result<Vec<u8>, String> {
    let canister = Principal::from_text(WATER_NEURON).expect("hardcoded principal");
    let arg = Encode!(&GetEventsArg {
        start: page_index * PAGE_EVENTS,
        length: PAGE_EVENTS,
    })
    .map_err(|error| error.to_string())?;
    agent
        .query(&canister, "get_events")
        .with_arg(arg)
        .call()
        .await
        .map_err(|error| format!("get_events page {page_index} failed: {error}"))
}

#[tokio::main]
async fn main() -> Result<(), String> {
    let directory = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: mainnet_events <directory>")?,
    );
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?;

    let agent = Agent::builder()
        .with_url(IC_URL)
        .with_identity(AnonymousIdentity)
        .build()
        .map_err(|error| format!("agent: {error}"))?;

    let pages_cached = (0..PAGES_MAX)
        .take_while(|page_index| page_path(&directory, *page_index).exists())
        .count() as u64;

    for page_index in pages_cached..PAGES_MAX {
        let bytes = fetch_page(&agent, page_index).await?;
        let page = Decode!(&bytes, GetEventsPage)
            .map_err(|error| format!("page {page_index} decode failed: {error}"))?;
        let events_count = page.events.len() as u64;
        assert!(events_count <= PAGE_EVENTS);
        assert!(page_index * PAGE_EVENTS + events_count <= page.total_event_count);

        if events_count == PAGE_EVENTS {
            write_atomically(&page_path(&directory, page_index), &bytes)?;
            continue;
        }

        write_atomically(&tail_path(&directory), &bytes)?;
        println!(
            "{} events: {pages_cached} pages were cached, {} fetched, plus a tail of {events_count}",
            page.total_event_count,
            page_index - pages_cached,
        );
        return Ok(());
    }
    Err(format!("the log has more than {PAGES_MAX} pages"))
}
