//! "A door left open".

// ANCHOR: door_left_open
use crabode::prelude::*;

use crate::generated::entities::binary_sensor;

const FRONT_DOOR: BinarySensor = binary_sensor::FRONT_DOOR;
const OPEN_FOR: Duration = Duration::from_secs(5 * 60);
const REPEAT_AFTER: Duration = Duration::from_secs(10 * 60);

fn notify(message: &str) -> ServiceCall {
    ServiceCall::new("notify", "mobile_app_alex_phone").field("message", message)
}

async fn door_left_open(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(FRONT_DOOR.on()).for_at_least(OPEN_FOR).await;

        let mut closed = ha.wait_until(FRONT_DOOR.off());
        let mut minutes = OPEN_FOR.as_secs() / 60;
        loop {
            let message = format!("The front door has been open for {minutes} minutes");
            ha.call(&notify(&message)).await?;
            tokio::select! {
                () = &mut closed => break,
                () = ha.sleep(REPEAT_AFTER) => minutes += REPEAT_AFTER.as_secs() / 60,
            }
        }
        ha.call(&notify("The front door is closed")).await?;
    }
}
// ANCHOR_END: door_left_open

#[cfg(test)]
mod tests {
    use crabode::testkit::{Scenario, off, on};

    use super::*;

    fn scenario() -> Scenario {
        Scenario::new()
            .state(FRONT_DOOR, off())
            .automation("door_left_open", door_left_open)
    }

    // ANCHOR: door_left_open_test
    #[tokio::test(start_paused = true)]
    async fn a_door_left_open_is_reported_again_and_again_until_it_closes() {
        let run = scenario().start().await;

        run.set(FRONT_DOOR, on()).await;
        run.expect_nothing_for(Duration::from_secs(4 * 60)).await;
        run.advance(Duration::from_secs(60)).await;
        run.expect_call(&notify("The front door has been open for 5 minutes"));

        run.advance(REPEAT_AFTER).await;
        run.expect_call(&notify("The front door has been open for 15 minutes"));

        run.set(FRONT_DOOR, off()).await;
        run.expect_call(&notify("The front door is closed"));
        run.expect_nothing_for(Duration::from_secs(3600)).await;

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_door_that_closes_in_time_says_nothing() {
        let run = scenario().start().await;

        run.set(FRONT_DOOR, on()).await;
        run.advance(Duration::from_secs(4 * 60)).await;
        run.set(FRONT_DOOR, off()).await;
        run.expect_nothing_for(Duration::from_secs(3600)).await;

        run.finish().await;
    }
    // ANCHOR_END: door_left_open_test
}
