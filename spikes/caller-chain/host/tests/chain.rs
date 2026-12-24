//! Check which callers the core sees when the same component plays different modules.

use caller_chain_host::{Core, Task};
use wasmtime::Result;

const GUEST: &[u8] = include_bytes!(env!("CALLER_CHAIN_GUEST"));

#[test]
fn direct_call_carries_its_caller() -> Result<()> {
    let core = Core::new(GUEST, &["terminal", "git"])?;
    assert_eq!(core.use_view("terminal", "git", Task::Read)?, Ok(()));
    let reads = core.reads();
    assert_eq!(reads.len(), 2);
    assert_eq!(reads[0].modules(), ["terminal", "git"]);
    assert_eq!(reads[1].modules(), ["terminal"]);
    assert_eq!(core.handles("terminal"), Some(0));
    assert_eq!(core.handles("git"), Some(0));
    Ok(())
}

#[test]
fn unavailable_receiver_fails_the_call() -> Result<()> {
    for receiver in ["missing", "terminal"] {
        let core = Core::new(GUEST, &["terminal"])?;
        assert_eq!(core.use_view("terminal", receiver, Task::Read)?, Err(()));
        let reads = core.reads();
        assert_eq!(reads.len(), 1);
        assert_eq!(reads[0].modules(), ["terminal"]);
        assert_eq!(core.handles("terminal"), Some(0));
    }
    Ok(())
}

#[test]
fn stopped_receiver_leaves_its_caller_running() -> Result<()> {
    let core = Core::new(GUEST, &["terminal", "git"])?;
    for _ in 0..1_023 {
        assert_eq!(core.use_view("terminal", "git", Task::Keep)?, Ok(()));
    }
    assert_eq!(core.handles("git"), Some(1_023));

    assert_eq!(core.use_view("terminal", "git", Task::Claim)?, Err(()));
    assert_eq!(core.handles("git"), None);
    assert_eq!(core.handles("terminal"), Some(0));
    let reads = core.reads();
    assert_eq!(reads.len(), 1_024);
    for chain in reads {
        assert_eq!(chain.modules(), ["terminal"]);
    }

    assert_eq!(core.use_view("terminal", "git", Task::Read)?, Err(()));
    let reads = core.reads();
    assert_eq!(reads.len(), 1_025);
    assert_eq!(reads[1_024].modules(), ["terminal"]);
    Ok(())
}

#[test]
fn deferred_work_keeps_each_caller() -> Result<()> {
    let core = Core::new(GUEST, &["terminal", "history", "git"])?;
    for id in ["terminal", "history"] {
        assert_eq!(core.use_view(id, "git", Task::Keep)?, Ok(()));
        assert_eq!(core.handles(id), Some(0));
    }
    assert_eq!(core.handles("git"), Some(2));
    assert_eq!(core.reads().len(), 2);
    core.fire_timer("git")?;
    let reads = core.reads();
    assert_eq!(reads.len(), 5);
    assert_eq!(reads[0].modules(), ["terminal"]);
    assert_eq!(reads[1].modules(), ["history"]);
    assert_eq!(reads[2].modules(), ["terminal", "git"]);
    assert_eq!(reads[3].modules(), ["history", "git"]);
    assert_eq!(reads[4].modules(), ["git"]);
    assert_eq!(core.handles("git"), Some(0));
    Ok(())
}

#[test]
fn timer_begins_a_chain() -> Result<()> {
    let core = Core::new(GUEST, &["git"])?;
    core.fire_timer("git")?;
    let reads = core.reads();
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0].modules(), ["git"]);
    assert_eq!(core.handles("git"), Some(0));
    Ok(())
}

#[test]
fn refuses_a_made_up_handle() -> Result<()> {
    for number in [0, 1, 7, u32::MAX] {
        let core = Core::new(GUEST, &["git"])?;
        let error = core.forge("git", number).unwrap_err();
        assert_eq!(
            error.root_cause().to_string(),
            format!("unknown handle index {number}")
        );
        assert!(core.reads().is_empty());
        assert_eq!(core.handles("git"), None);
    }
    Ok(())
}

#[test]
fn refuses_a_handle_of_another_module() -> Result<()> {
    let core = Core::new(GUEST, &["terminal", "git"])?;
    assert_eq!(core.use_view("terminal", "git", Task::Keep)?, Ok(()));
    let number = core.kept("git")?;
    core.forge("git", number)?;
    let before = core.reads();
    assert_eq!(before.len(), 2);
    assert_eq!(before[0].modules(), ["terminal"]);
    assert_eq!(before[1].modules(), ["terminal", "git"]);

    let error = core.forge("terminal", number).unwrap_err();
    assert_eq!(
        error.root_cause().to_string(),
        format!("unknown handle index {number}")
    );
    assert_eq!(core.reads(), before);
    assert_eq!(core.handles("terminal"), None);
    assert!(core.fire_timer("terminal").is_err());
    core.fire_timer("git")?;
    let after = core.reads();
    assert_eq!(after.len(), 4);
    assert_eq!(after[2].modules(), ["terminal", "git"]);
    assert_eq!(after[3].modules(), ["git"]);
    assert_eq!(core.handles("git"), Some(0));
    Ok(())
}

#[test]
fn same_number_names_each_modules_own_chain() -> Result<()> {
    let core = Core::new(GUEST, &["terminal", "git", "history"])?;
    assert_eq!(core.use_view("terminal", "git", Task::Keep)?, Ok(()));
    assert_eq!(core.use_view("git", "history", Task::Keep)?, Ok(()));
    let number = core.kept("git")?;
    assert_eq!(number, core.kept("history")?);

    core.forge("git", number)?;
    core.forge("history", number)?;
    let reads = core.reads();
    assert_eq!(reads.len(), 4);
    assert_eq!(reads[0].modules(), ["terminal"]);
    assert_eq!(reads[1].modules(), ["git"]);
    assert_eq!(reads[2].modules(), ["terminal", "git"]);
    assert_eq!(reads[3].modules(), ["git", "history"]);
    Ok(())
}

/// Once Wasmtime reuses the slot, the number names another handle.
#[test]
fn refuses_a_dropped_handle() -> Result<()> {
    let core = Core::new(GUEST, &["terminal", "git"])?;
    assert_eq!(core.use_view("terminal", "git", Task::Keep)?, Ok(()));
    let number = core.kept("git")?;
    core.fire_timer("git")?;
    assert_eq!(core.handles("git"), Some(0));
    let before = core.reads();
    assert_eq!(before.len(), 3);
    assert_eq!(before[0].modules(), ["terminal"]);
    assert_eq!(before[1].modules(), ["terminal", "git"]);
    assert_eq!(before[2].modules(), ["git"]);

    let error = core.forge("git", number).unwrap_err();
    assert_eq!(
        error.root_cause().to_string(),
        format!("unknown handle index {number}")
    );
    assert_eq!(core.reads(), before);
    assert_eq!(core.handles("git"), None);
    Ok(())
}

#[test]
fn cannot_detect_claimed_work() -> Result<()> {
    let core = Core::new(GUEST, &["terminal", "git"])?;
    assert_eq!(core.use_view("terminal", "git", Task::Claim)?, Ok(()));
    let reads = core.reads();
    assert_eq!(reads.len(), 2);
    assert_eq!(reads[0].modules(), ["git"]);
    assert_eq!(reads[1].modules(), ["terminal"]);
    assert_eq!(core.handles("git"), Some(0));
    Ok(())
}

#[test]
fn limits_handles() -> Result<()> {
    let core = Core::new(GUEST, &["terminal", "git"])?;
    for _ in 0..1_024 {
        assert_eq!(core.use_view("terminal", "git", Task::Keep)?, Ok(()));
    }
    assert_eq!(core.handles("git"), Some(1_024));
    assert_eq!(core.use_view("terminal", "git", Task::Keep)?, Err(()));
    assert_eq!(core.handles("git"), Some(1_024));
    assert_eq!(core.handles("terminal"), Some(0));
    core.fire_timer("git")?;
    assert_eq!(core.handles("git"), Some(0));
    Ok(())
}
