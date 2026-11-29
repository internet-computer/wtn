//! Replays the mainnet event log cached by `scripts/replay_mainnet_events.sh`.

use crate::state::audit::apply_state_transition;
use crate::state::event::{Event, EventType, GetEventsResult, MAX_EVENTS_PER_QUERY};
use crate::state::{State, WithdrawalStatus};
use candid::Decode;
use std::path::{Path, PathBuf};

const PAGES_MAX: u64 = 10_000;

fn decode_page(path: &Path) -> GetEventsResult {
    let bytes =
        std::fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    Decode!(&bytes, GetEventsResult)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn read_cached_events() -> Vec<Event> {
    let directory =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("test_resources/mainnet_events");
    assert!(
        directory.is_dir(),
        "no cached events in {}, run scripts/replay_mainnet_events.sh",
        directory.display()
    );

    let mut events = Vec::new();
    for page_index in 0..PAGES_MAX {
        let path = directory.join(format!("page_{page_index:06}.candid"));
        if !path.exists() {
            break;
        }
        let page = decode_page(&path);
        assert_eq!(
            page.events.len() as u64,
            MAX_EVENTS_PER_QUERY,
            "{} is not a full page",
            path.display()
        );
        events.extend(page.events);
    }

    let tail = decode_page(&directory.join("tail.candid"));
    assert!((tail.events.len() as u64) < MAX_EVENTS_PER_QUERY);
    events.extend(tail.events);
    assert_eq!(
        events.len() as u64,
        tail.total_event_count,
        "the cached pages and the tail disagree, fetch again"
    );
    events
}

#[test]
#[ignore = "needs the cached mainnet event log, run scripts/replay_mainnet_events.sh"]
fn should_replay_mainnet_events() {
    let events = read_cached_events();
    let (first, rest) = events.split_first().expect("the event log is empty");
    let mut state = match &first.payload {
        EventType::Init(init_arg) => State::from_init_args(init_arg.clone()),
        other => panic!("the first event must be Init, got {other:?}"),
    };
    for event in rest {
        apply_state_transition(&mut state, &event.payload, event.timestamp);
    }

    // Every withdrawal that reached a neuron is indexed, finished and cancelled ones included.
    let mut withdrawals_with_neuron: u64 = 0;
    for (withdrawal_id, request) in &state.withdrawal_id_to_request {
        let Some(neuron_id) = request.neuron_id else {
            assert!(
                state.withdrawal_to_split.contains(withdrawal_id),
                "withdrawal {withdrawal_id} has no neuron and is not waiting to split"
            );
            continue;
        };
        withdrawals_with_neuron += 1;
        assert_eq!(
            state.neuron_id_to_withdrawal_id(neuron_id),
            Some(*withdrawal_id)
        );
    }
    assert_eq!(
        state.neuron_id_to_withdrawal_id.len() as u64,
        withdrawals_with_neuron
    );

    // The active entries are exactly the withdrawals the timers still drive.
    let (mut active, mut finalized, mut cancelled) = (0_u64, 0_u64, 0_u64);
    for (neuron_id, withdrawal_id) in &state.neuron_id_to_withdrawal_id {
        match state.get_withdrawal_status(*withdrawal_id) {
            WithdrawalStatus::WaitingToStartDissolving {
                neuron_id: status_neuron_id,
            }
            | WithdrawalStatus::WaitingDissolvement {
                neuron_id: status_neuron_id,
            } => {
                assert_eq!(status_neuron_id, *neuron_id);
                active += 1;
            }
            WithdrawalStatus::ConversionDone { .. } => finalized += 1,
            WithdrawalStatus::Cancelled => cancelled += 1,
            status @ (WithdrawalStatus::WaitingToSplitNeuron | WithdrawalStatus::NotFound) => {
                panic!("withdrawal {withdrawal_id} of neuron {neuron_id:?} is {status:?}")
            }
        }
    }
    assert_eq!(
        active,
        (state.withdrawal_to_start_dissolving.len() + state.withdrawal_to_disburse.len()) as u64
    );
    assert_eq!(finalized, state.withdrawal_finalized.len() as u64);
    assert_eq!(cancelled, state.withdrawal_cancelled.len() as u64);

    // Every transfer still queued on mainnet is one the current rules send.
    let icp_receivers = [state.get_6m_neuron_account(), state.get_sns_account()];
    for transfer in state.pending_transfers.values() {
        assert_ne!(
            crate::transfer_action(transfer, &icp_receivers),
            crate::TransferAction::Skip,
            "pending transfer {transfer:?} would be skipped"
        );
    }

    println!(
        "replayed {} events: {active} active, {finalized} finalized, {cancelled} cancelled withdrawals, {} pending transfers",
        events.len(),
        state.pending_transfers.len()
    );
}
