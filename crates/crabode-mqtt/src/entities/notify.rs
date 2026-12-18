//! A notify entity: a place Home Assistant sends messages to.

use serde_json::Map;

use super::base::{Commands, Common, Core, Declared, Spec, common_settings};
use super::kinds::{attributes_topic, command_topic, handle_common, insert, lossy};
use super::{DeclareError, Entities};
use crate::PublishError;

/// Builder of a [`Notify`]. From [`Entities::notify`].
#[derive(Debug, Clone)]
pub struct NotifyBuilder {
    entities: Entities,
    common: Common,
}

impl NotifyBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
        }
    }

    common_settings!();

    /// The topic Home Assistant sends the messages to. Default: `<base>/<object_id>/set`.
    #[must_use]
    pub fn command_topic(mut self, topic: impl Into<String>) -> Self {
        self.common.command_topic = Some(topic.into());
        self
    }

    /// Announces the notify entity to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    pub async fn declare(self) -> Result<Notify, DeclareError> {
        let topic = command_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "command_topic", topic.clone());
        let Declared { core, commands } = self
            .entities
            .declare_spec(Spec {
                component: "notify".into(),
                attributes_topic: attributes_topic(&self.entities, &self.common),
                common: self.common,
                config,
                state_topics: vec![],
                commands: vec![topic],
            })
            .await?;
        let commands = Commands::new(&core, commands, |_, message| Ok(lossy(&message.payload)));
        Ok(Notify { core, commands })
    }
}

/// A notify entity. From [`NotifyBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Notify {
    core: Core,
    commands: Commands<String>,
}

impl Notify {
    handle_common!();

    /// The messages, as sent by `notify.send_message`. Home Assistant does not send the
    /// title.
    #[must_use]
    pub fn commands(&self) -> Commands<String> {
        self.commands.clone()
    }
}
