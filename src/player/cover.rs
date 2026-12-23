//! The cover of the track that plays. Its picture is read when the track loads, as a playlist would hold thousands of them.

use std::rc::Rc;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
#[cfg(feature = "web")]
use web_sys::{Blob, BlobPropertyBag};

#[cfg(feature = "web")]
use super::describe_js;
use super::{Media, ObjectUrl, Player};
use crate::files;
#[cfg(feature = "web")]
use crate::i18n::t;
use crate::tags::Cover;

impl Player {
    /// Shows the cover of the current entry, read from its file, or none where it has none or its tags are not read yet.
    pub(super) fn show_cover(mut self) {
        let current = self.playlist.peek().current().and_then(|entry| {
            let covered = entry.meta().is_some_and(|m| m.has_cover);
            match &entry.media {
                Media::File(file) if covered => Some((entry.id, file.clone())),
                _ => None,
            }
        });
        let shown = self.cover.peek().as_ref().map(|(id, _)| *id);
        let wanted = current.as_ref().map(|(id, _)| *id);
        if shown.is_some() && shown != wanted {
            self.hide_cover();
        }
        let asked = *self.cover_asked.peek();
        if asked != wanted {
            self.cover_asked.set(wanted);
        }
        let Some((id, file)) = current.filter(|_| shown != wanted && asked != wanted) else {
            return;
        };
        spawn_forever(async move {
            let read = files::read_tags(&file).await;
            // Another track may have come meanwhile.
            if *self.cover_asked.peek() == Some(id)
                && let Some(Ok(meta)) = read
                && let Some(cover) = meta.cover
            {
                self.set_cover(id, cover);
            }
        });
    }

    pub(super) fn set_cover(mut self, id: u64, cover: Cover) {
        #[cfg(feature = "web")]
        {
            let options = BlobPropertyBag::new();
            options.set_type(&cover.mime);
            let bytes = js_sys::Uint8Array::from(cover.data.as_slice());
            let url =
                Blob::new_with_u8_array_sequence_and_options(&js_sys::Array::of1(&bytes), &options)
                    .map_err(|err| describe_js(&err))
                    .and_then(|blob| ObjectUrl::new(&blob));
            match url {
                Ok(url) => self.cover.set(Some((id, Rc::new(url)))),
                Err(err) => {
                    self.cover.set(None);
                    self.warn(t!("cannot show the cover: {reason}", reason = err));
                }
            }
        }
        #[cfg(feature = "desktop")]
        {
            if let Ok(mut slot) = self.cover_data.peek().lock() {
                *slot = Some((id, cover.mime, cover.data));
            }
            let url = ObjectUrl::from_asset(format!("/ffplayx/cover/{id}"));
            self.cover.set(Some((id, Rc::new(url))));
        }
    }

    pub(super) fn hide_cover(mut self) {
        #[cfg(feature = "desktop")]
        if let Ok(mut slot) = self.cover_data.peek().lock() {
            *slot = None;
        }
        self.cover.set(None);
    }
}
