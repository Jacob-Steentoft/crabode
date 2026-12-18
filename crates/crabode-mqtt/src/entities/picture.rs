//! A camera and an image: pictures the program publishes as raw bytes.

use serde_json::Map;

use super::base::{Common, Core, common_settings};
use super::kinds::{handle_common, insert};
use super::{DeclareError, Entities};
use crate::PublishError;

fn picture_payload(bytes: Vec<u8>) -> Result<Vec<u8>, PublishError> {
    if bytes.is_empty() {
        return Err(PublishError::Invalid("a picture may not be empty"));
    }
    Ok(bytes)
}

/// Builder of a [`Camera`]. From [`Entities::camera`].
///
/// A camera publishes its latest picture as raw bytes, retained, on its topic (default
/// `<base>/<object_id>/image`); Home Assistant shows the last one.
#[derive(Debug, Clone)]
pub struct CameraBuilder {
    entities: Entities,
    common: Common,
    topic: Option<String>,
}

impl CameraBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            topic: None,
        }
    }

    common_settings!();

    /// The topic of the pictures. Default: `<base>/<object_id>/image`.
    #[must_use]
    pub fn topic(mut self, topic: impl Into<String>) -> Self {
        self.topic = Some(topic.into());
        self
    }

    /// Announces the camera to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// See [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Camera, DeclareError> {
        let topic = self
            .topic
            .clone()
            .unwrap_or_else(|| self.entities.default_topic(&self.common.object_id, "image"));
        let mut config = Map::new();
        insert(&mut config, "topic", topic.clone());
        let declared = self
            .entities
            .declare_kind("camera", self.common, config, vec![topic.clone()], vec![])
            .await?;
        Ok(Camera {
            core: declared.core,
            topic,
        })
    }
}

/// A camera. From [`CameraBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Camera {
    core: Core,
    topic: String,
}

impl Camera {
    handle_common!();

    /// Publishes a picture (JPEG, PNG, ...: Home Assistant serves the bytes as they are),
    /// retained, unless it is the one published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for no bytes; otherwise see [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_image(&self, bytes: impl Into<Vec<u8>>) -> Result<(), PublishError> {
        self.core
            .set(&self.topic, picture_payload(bytes.into())?, false)
            .await
    }

    /// The picture that was retained before this declaration, if the broker had one.
    #[must_use]
    pub fn restored(&self) -> Option<Vec<u8>> {
        self.core.restored(&self.topic).map(<[u8]>::to_vec)
    }

    /// The topic of the pictures.
    #[must_use]
    pub fn topic(&self) -> &str {
        &self.topic
    }
}

/// Builder of an [`Image`]. From [`Entities::image`].
///
/// An image is either pictures the program publishes as raw bytes, retained (default topic
/// `<base>/<object_id>/image`, with a [`content_type`](Self::content_type)), or, with
/// [`url`](Self::url), addresses Home Assistant fetches the picture from (default topic
/// `<base>/<object_id>/url`).
#[derive(Debug, Clone)]
pub struct ImageBuilder {
    entities: Entities,
    common: Common,
    url: bool,
    content_type: Option<String>,
    topic: Option<String>,
}

impl ImageBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            url: false,
            content_type: None,
            topic: None,
        }
    }

    common_settings!();

    /// Whether the program publishes addresses instead of pictures. Default: no.
    #[must_use]
    pub fn url(mut self, url: bool) -> Self {
        self.url = url;
        self
    }

    /// The type of the pictures (`image/png`). Default: Home Assistant's, `image/jpeg`.
    #[must_use]
    pub fn content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = Some(content_type.into());
        self
    }

    /// The topic of the pictures or addresses.
    #[must_use]
    pub fn topic(mut self, topic: impl Into<String>) -> Self {
        self.topic = Some(topic.into());
        self
    }

    /// Announces the image to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] for a content type with addresses (Home Assistant refuses
    /// it); otherwise see [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Image, DeclareError> {
        if self.url && self.content_type.is_some() {
            return Err(DeclareError::Invalid(
                "an image of addresses has no content type".into(),
            ));
        }
        let suffix = if self.url { "url" } else { "image" };
        let topic = self
            .topic
            .clone()
            .unwrap_or_else(|| self.entities.default_topic(&self.common.object_id, suffix));
        let mut config = Map::new();
        insert(
            &mut config,
            if self.url { "url_topic" } else { "image_topic" },
            topic.clone(),
        );
        if let Some(content_type) = &self.content_type {
            insert(&mut config, "content_type", content_type.clone());
        }
        let declared = self
            .entities
            .declare_kind("image", self.common, config, vec![topic.clone()], vec![])
            .await?;
        Ok(Image {
            core: declared.core,
            topic,
            url: self.url,
        })
    }
}

/// An image. From [`ImageBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Image {
    core: Core,
    topic: String,
    url: bool,
}

impl Image {
    handle_common!();

    /// Publishes a picture of the declared content type, retained, unless it is the one
    /// published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for no bytes or an image declared with
    /// [`url`](ImageBuilder::url); otherwise see [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_image(&self, bytes: impl Into<Vec<u8>>) -> Result<(), PublishError> {
        if self.url {
            return Err(PublishError::Invalid(
                "the image was declared with addresses",
            ));
        }
        self.core
            .set(&self.topic, picture_payload(bytes.into())?, false)
            .await
    }

    /// Publishes the address Home Assistant fetches the picture from, unless it is the one
    /// published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for an image declared without [`url`](ImageBuilder::url) or
    /// an address that is not `http(s)://`; otherwise see [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set_url(&self, url: &str) -> Result<(), PublishError> {
        if !self.url {
            return Err(PublishError::Invalid(
                "the image was declared for pictures, not addresses",
            ));
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(PublishError::Invalid("not an http(s) address"));
        }
        self.core
            .set(&self.topic, url.as_bytes().to_vec(), false)
            .await
    }

    /// The topic of the pictures or addresses.
    #[must_use]
    pub fn topic(&self) -> &str {
        &self.topic
    }
}
