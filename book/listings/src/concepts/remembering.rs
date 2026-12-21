//! The listings of "Remembering" (3.8).

#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use crabode::entity::{Cover, InputSelect};
use crabode::prelude::*;
use crabode::{Store, Timestamp};

use crate::generated::entities::{cover, input_select};
use crate::generated::services::notify;

const GARAGE_DOOR: Cover = cover::GARAGE_DOOR;
const HOUSE_MODE: InputSelect = input_select::HOUSE_MODE;

// ANCHOR: garage_reminder
async fn garage_reminder(ha: Ha) -> AutomationResult {
    loop {
        if ha.holds(&GARAGE_DOOR.closed()) {
            ha.store().remove("told_at").await?;
        }
        ha.wait_until(GARAGE_DOOR.open())
            .for_at_least(Duration::from_secs(30 * 60))
            .await;
        if ha.store().get::<Timestamp>("told_at")?.is_none() {
            ha.call(&notify::MobileAppAlexPhone::new(
                "The garage door has been open for half an hour",
            ))
            .await?;
            ha.store().set("told_at", &ha.now_timestamp()).await?;
        }
        ha.wait_until(GARAGE_DOOR.closed()).await;
        ha.store().remove("told_at").await?;
    }
}
// ANCHOR_END: garage_reminder

// ANCHOR: shared
async fn note_the_night(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(HOUSE_MODE.option_is("night")).await;
        ha.shared_store()
            .set("night_began", &ha.now_timestamp())
            .await?;
    }
}

async fn report_the_night(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(HOUSE_MODE.option_is("day")).await;
        if let Some(began) = ha.shared_store().get::<Timestamp>("night_began")? {
            let slept = ha.now_timestamp().duration_since(began);
            tracing::info!(?slept, "the night is over");
        }
    }
}
// ANCHOR_END: shared

// ANCHOR: file
async fn keep_in_a_file(path: &Path) -> Result<(), BoxError> {
    let store = Store::open(path)?;
    store
        .scoped("garage_reminder")
        .set("told_at", &Timestamp::UNIX_EPOCH)
        .await?;
    store.set("guests", &["Alex", "Sam"]).await?;
    Ok(())
}
// ANCHOR_END: file

#[cfg(test)]
mod tests {
    use std::fs;

    use crabode::testkit::{Level, Scenario, call, raw_state};

    use super::*;

    const HALF_AN_HOUR: Duration = Duration::from_secs(30 * 60);

    fn told() -> ServiceCall {
        call(&notify::MobileAppAlexPhone::new(
            "The garage door has been open for half an hour",
        ))
    }

    // ANCHOR: test_garage
    #[tokio::test(start_paused = true)]
    async fn the_reminder_is_sent_once_also_across_a_restart() {
        let run = Scenario::new()
            .state(GARAGE_DOOR, raw_state("open"))
            .automation("garage_reminder", garage_reminder)
            .start()
            .await;

        run.advance(HALF_AN_HOUR).await;
        run.expect_calls([told()]);
        assert!(
            run.remembered::<Timestamp>("garage_reminder", "told_at")
                .is_some()
        );

        run.restart_program().await;
        run.advance(2 * HALF_AN_HOUR).await;
        run.expect_no_calls();

        run.set(GARAGE_DOOR, raw_state("closed")).await;
        assert_eq!(
            run.remembered::<Timestamp>("garage_reminder", "told_at"),
            None
        );

        run.finish().await;
    }
    // ANCHOR_END: test_garage

    #[tokio::test(start_paused = true)]
    async fn a_mark_left_while_the_program_was_away_is_cleared_when_the_door_is_closed() {
        let run = Scenario::new()
            .remembers("garage_reminder", "told_at", &Timestamp::UNIX_EPOCH)
            .state(GARAGE_DOOR, raw_state("closed"))
            .automation("garage_reminder", garage_reminder)
            .start()
            .await;

        run.set(GARAGE_DOOR, raw_state("open")).await;
        run.advance(HALF_AN_HOUR).await;
        run.expect_calls([told()]);

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn what_an_earlier_run_remembered_is_there_at_the_start() {
        let run = Scenario::new()
            .remembers("garage_reminder", "told_at", &Timestamp::UNIX_EPOCH)
            .state(GARAGE_DOOR, raw_state("open"))
            .automation("garage_reminder", garage_reminder)
            .start()
            .await;

        run.advance(HALF_AN_HOUR).await;
        run.expect_no_calls();

        run.finish().await;
    }

    // ANCHOR: test_shared
    #[tokio::test(start_paused = true)]
    async fn two_automations_share_a_value_through_the_shared_store() {
        let run = Scenario::new()
            .state(HOUSE_MODE, raw_state("day"))
            .automation("note_the_night", note_the_night)
            .automation("report_the_night", report_the_night)
            .start()
            .await;

        run.set(HOUSE_MODE, raw_state("night")).await;
        run.advance(Duration::from_secs(8 * 3600)).await;
        run.set(HOUSE_MODE, raw_state("day")).await;
        run.expect_log(Level::INFO, ["the night is over", "slept=8h"]);

        run.finish().await;
    }
    // ANCHOR_END: test_shared

    // ANCHOR: test_file
    #[tokio::test]
    async fn the_file_holds_the_values_as_json() {
        let folder = std::env::temp_dir().join(format!("crabode-book-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("store.json");

        keep_in_a_file(&path).await.unwrap();

        assert_eq!(
            fs::read_to_string(&path).unwrap().replace("\r\n", "\n"),
            "{\n  \"garage_reminder/told_at\": \"1970-01-01T00:00:00Z\",\n  \"guests\": [\n    \"Alex\",\n    \"Sam\"\n  ]\n}\n"
        );
        let reopened = Store::open(&path).unwrap();
        assert_eq!(
            reopened
                .scoped("garage_reminder")
                .get::<Timestamp>("told_at")
                .unwrap(),
            Some(Timestamp::UNIX_EPOCH)
        );
        assert_eq!(
            reopened.get::<Vec<String>>("guests").unwrap(),
            Some(vec!["Alex".to_owned(), "Sam".to_owned()])
        );
        drop(reopened);
        fs::remove_dir_all(&folder).unwrap();
    }
    // ANCHOR_END: test_file
}
