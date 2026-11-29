//! Image XObjects and inline images.

use lopdf::{ObjectId, Stream};

use super::interp::{Frame, Renderer};

impl<'a> Renderer<'a> {
    pub(crate) fn draw_image_xobject(&mut self, _s: &Stream, _id: Option<ObjectId>, _f: Frame<'a>) {
        self.warn(Some("Do"), "image rendering is not supported yet");
    }

    pub(crate) fn draw_inline_image(&mut self, _s: &Stream, _f: Frame<'a>) {
        self.warn(Some("BI"), "inline image rendering is not supported yet");
    }
}
