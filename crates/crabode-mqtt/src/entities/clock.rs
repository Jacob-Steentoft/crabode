//! Date, time and date-and-time entities: a value the program sets and Home Assistant can
//! change.

use serde_json::Map;

use super::base::{
    Commands, Common, Core, Declared, accept, command_topic_setting, common_settings,
    state_topic_setting, text,
};
use super::kinds::{command_topic, handle_common, insert, lossy, state_topic};
use super::{DeclareError, Entities};
use crate::PublishError;

macro_rules! clock_platform {
    (
        $builder:ident, $handle:ident, $value:ty, $component:literal, $what:literal,
        $from:ident, $example:literal
    ) => {
        #[doc = concat!("Builder of a [`", stringify!($handle), "`]. From [`Entities::", stringify!($from), "`].")]
        ///
        /// The state topic (default `<base>/<object_id>/state`) carries the value in ISO 8601
        #[doc = concat!("(`", $example, "`); Home Assistant sends a new one to the command topic")]
        /// (default `<base>/<object_id>/set`).
        #[derive(Debug, Clone)]
        pub struct $builder {
            entities: Entities,
            common: Common,
        }

        impl $builder {
            pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
                Self {
                    entities: entities.clone(),
                    common: Common::new(object_id),
                }
            }

            common_settings!();
            state_topic_setting!();
            command_topic_setting!();

            #[doc = concat!("Announces the ", $what, " to Home Assistant and returns its handle.")]
            ///
            /// # Errors
            ///
            /// See [`DeclareError`].
            ///
            /// # Cancel safety
            ///
            /// Cancel safe. Dropping the future before it completes lets go of the entity, so it
            /// can be declared again. The config is handed to the connection when the future first
            /// gets to publish it, so it is still sent, and it is published again after every
            /// reconnect. The one exception is a move onto a device that is under way (see
            /// [Devices](super#devices)): dropped between its steps, the old entity's migration is
            /// not finished.
            pub async fn declare(self) -> Result<$handle, DeclareError> {
                let state = state_topic(&self.entities, &self.common);
                let command = command_topic(&self.entities, &self.common);
                let mut config = Map::new();
                insert(&mut config, "state_topic", state.clone());
                insert(&mut config, "command_topic", command.clone());
                let Declared { core, commands } = self
                    .entities
                    .declare_kind($component, self.common, config, vec![state.clone()], vec![command])
                    .await?;
                let commands = Commands::new(&core, commands, |_, message| {
                    let text = text(message)?;
                    text.parse::<$value>()
                        .map_err(|error| format!("{text:?} is not a {}: {error}", $what))
                });
                Ok($handle {
                    core,
                    state_topic: state,
                    commands,
                })
            }
        }

        #[doc = concat!("A ", $what, " entity. From [`", stringify!($builder), "::declare`].")]
        #[derive(Debug, Clone)]
        pub struct $handle {
            core: Core,
            state_topic: String,
            commands: Commands<$value>,
        }

        impl $handle {
            handle_common!();

            #[doc = concat!("The ", $what, "s Home Assistant sets. Anything else is logged and skipped.")]
            #[must_use]
            pub fn commands(&self) -> Commands<$value> {
                self.commands.clone()
            }

            /// Takes every command as the new state, until the client is closed.
            ///
            /// # Cancel safety
            ///
            /// Cancel safe. Commands are read and applied one at a time; dropping the future
            /// between two loses nothing. One that has been read is not given back, but the state
            /// it set is still sent.
            pub async fn accept_commands(&self) {
                accept(&self.commands, |value| async move {
                    self.set(Some(value)).await
                })
                .await;
            }

            #[doc = concat!("Publishes the ", $what, ", or `None` for unknown, unless it is what was published last.")]
            ///
            /// # Errors
            ///
            /// See [`PublishError`].
            ///
            /// # Cancel safety
            ///
            /// Cancel safe. The value is remembered and handed to the connection when the future
            /// first runs, so dropping it while it waits for the broker loses only the result: the
            /// message is still sent.
            pub async fn set(&self, value: Option<$value>) -> Result<(), PublishError> {
                let payload = value.map_or_else(|| "None".to_string(), |value| value.to_string());
                self.core
                    .set(&self.state_topic, payload.into_bytes(), false)
                    .await
            }

            #[doc = concat!("The ", $what, " that was retained before this declaration, if the broker had one.")]
            #[must_use]
            pub fn restored(&self) -> Option<$value> {
                lossy(self.core.restored(&self.state_topic)?)
                    .trim()
                    .parse()
                    .ok()
            }

            /// The topic of the state.
            #[must_use]
            pub fn state_topic(&self) -> &str {
                &self.state_topic
            }
        }
    };
}

clock_platform!(
    DateBuilder,
    Date,
    jiff::civil::Date,
    "date",
    "date",
    date,
    "2026-12-24"
);
clock_platform!(
    TimeBuilder,
    Time,
    jiff::civil::Time,
    "time",
    "time",
    time,
    "07:30:00"
);
clock_platform!(
    DateTimeBuilder,
    DateTime,
    jiff::Timestamp,
    "datetime",
    "date and time",
    datetime,
    "2026-12-24T18:00:00Z"
);
