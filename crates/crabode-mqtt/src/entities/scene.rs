//! A scene.

use serde_json::Map;

use super::base::{Commands, Common, Core, Declared, Spec, common_settings, text};
use super::kinds::{attributes_topic, handle_common, insert};
use super::{DeclareError, Entities};
use crate::PublishError;

/// Builder of a [`Scene`]. From [`Entities::scene`].
#[derive(Debug, Clone)]
pub struct SceneBuilder {
    entities: Entities,
    common: Common,
    payload_on: Option<String>,
}

impl SceneBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            payload_on: None,
        }
    }

    common_settings!();

    /// The topic Home Assistant sends the activation to. Default:
    /// `<base>/<object_id>/activate`.
    #[must_use]
    pub fn command_topic(mut self, topic: impl Into<String>) -> Self {
        self.common.command_topic = Some(topic.into());
        self
    }

    /// The payload of an activation. Default: `ON`.
    #[must_use]
    pub fn payload_on(mut self, payload: impl Into<String>) -> Self {
        self.payload_on = Some(payload.into());
        self
    }

    /// Announces the scene to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] for an empty payload; otherwise see [`DeclareError`].
    pub async fn declare(self) -> Result<Scene, DeclareError> {
        if self.payload_on.as_deref() == Some("") {
            return Err(DeclareError::Invalid("the payload may not be empty".into()));
        }
        let command_topic = self.common.command_topic.clone().unwrap_or_else(|| {
            self.entities
                .default_topic(&self.common.object_id, "activate")
        });
        let mut config = Map::new();
        insert(&mut config, "command_topic", command_topic.clone());
        if let Some(payload) = &self.payload_on {
            insert(&mut config, "payload_on", payload.clone());
        }
        let Declared { core, commands } = self
            .entities
            .declare_spec(Spec {
                component: "scene".into(),
                attributes_topic: attributes_topic(&self.entities, &self.common),
                common: self.common,
                config,
                state_topics: vec![],
                commands: vec![command_topic],
            })
            .await?;
        let payload = self.payload_on.unwrap_or_else(|| "ON".into());
        let commands = Commands::new(&core, commands, move |_, message| {
            let text = text(message)?;
            if text == payload {
                Ok(())
            } else {
                Err(format!("{text:?} is not {payload:?}"))
            }
        });
        Ok(Scene { core, commands })
    }
}

/// A scene that Home Assistant can activate. From [`SceneBuilder::declare`]. A scene has no
/// state; each activation is one `()` on [`commands`](Self::commands).
#[derive(Debug, Clone)]
pub struct Scene {
    core: Core,
    commands: Commands<()>,
}

impl Scene {
    handle_common!();

    /// The activations.
    #[must_use]
    pub fn commands(&self) -> Commands<()> {
        self.commands.clone()
    }
}
