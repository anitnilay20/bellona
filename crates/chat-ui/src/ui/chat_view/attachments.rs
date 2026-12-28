//! Attaching images, files and folders to a message.

use super::*;

impl ChatView {
    // Images.

    pub fn attach_image(&mut self, name: String, image: Image, cx: &mut Context<Self>) {
        let media_type = match image.format {
            ImageFormat::Png => "image/png",
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::Gif => "image/gif",
            ImageFormat::Webp => "image/webp",
            _ => {
                self.transcript.push_notice(
                    NoticeKind::Warning,
                    format!("{name}: only PNG, JPEG, GIF and WebP images can be sent."),
                );
                self.sync_scroller(cx);
                cx.notify();
                return;
            }
        };
        use base64::Engine as _;
        let data = ImageData {
            media_type: media_type.into(),
            data: base64::engine::general_purpose::STANDARD.encode(image.bytes()),
        };
        self.attachments.push(Attachment {
            name,
            image: Arc::new(image),
            data,
        });
        cx.notify();
    }

    pub fn attach_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut others = Vec::new();
        for path in paths {
            let format = match path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("png") => Some(ImageFormat::Png),
                Some("jpg" | "jpeg") => Some(ImageFormat::Jpeg),
                Some("gif") => Some(ImageFormat::Gif),
                Some("webp") => Some(ImageFormat::Webp),
                _ => None,
            };
            match format.and_then(|f| Some((f, std::fs::read(&path).ok()?))) {
                Some((format, bytes)) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.attach_image(name, Image::from_bytes(format, bytes), cx);
                }
                // Other files go in as @-mentions, which Claude Code reads.
                None => others.push(format!(
                    "@{}",
                    crate::chat_core::tools::display_path(&path.to_string_lossy(), &self.cwd)
                )),
            }
        }
        if !others.is_empty() {
            self.composer.update(cx, |c, cx| {
                let mut text = c.value().to_string();
                if !text.is_empty() && !text.ends_with(' ') {
                    text.push(' ');
                }
                text.push_str(&others.join(" "));
                text.push(' ');
                c.set_value(text, window, cx);
                c.focus(window, cx);
            });
        }
    }

    pub(crate) fn pick_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update_in(cx, |this, window, cx| this.attach_paths(paths, window, cx));
            }
        })
        .detach();
    }

    pub(crate) fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| this.set_cwd(path, window, cx));
            }
        })
        .detach();
    }
}
