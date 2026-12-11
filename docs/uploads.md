# Uploads

Bind file inputs to temporary uploads, validate their contents, and move only the accepted files into your application's storage.

Use an `Option<TemporaryUpload>` for one file and `Vec<TemporaryUpload>`
for a multiple input. Mark the field with rules such as
`#[upload(image, max_kilobytes(2048))]`. Add a MIME allow-list if you
only want a few formats. A browser's `accept` attribute is only a picker hint.

```blade
<input type="file" wire:model="photo" accept="image/png,image/jpeg,image/webp">
```

Call `photo.store("avatars").await` in an authorized action to write the
accepted file under a generated name. Use `.disk("avatars")` on that
store operation to select a different configured disk. If you use
`store_as`, choose the path and name on the server. When an action needs
the file bytes in memory (for example to pass them to an existing storage
service), call `photo.bytes(max_bytes).await` with an explicit byte
ceiling; it checks the upload seal and sidecar metadata, returns 403 if
the upload seal is invalid for the active session, returns 404 after
deletion or expiry, and returns 422 if the stored file exceeds `max_bytes`
or disagrees with its validated size. Use `temporary_url`
for a signed preview URL after the upload finishes. Render that URL in
`src`; do not render the original filename as HTML. See the demo avatar.

## Local disk

Set `temporary_file_upload.disk` to a private Laravel disk, or leave
it unset to use Laravel's default disk. Local uploads go through
Oxwire's signed multipart route. After a successful upload, Oxwire
sweeps its own files and metadata older than 24 hours, at most once per
minute per application instance. Schedule `oxwire:clean-uploads` to sweep
during idle periods too. Set `cleanup = false` to disable both local
sweeps. This does not change signed file lifetimes or any installed bucket
lifecycle rules.

## Direct S3 uploads

Enable Oxwire's `s3` feature, register a private S3 disk in Laravel,
and select it as the temporary upload disk. Allow PUT from your site's
origin in the bucket's CORS settings. The browser uploads one file at a
time to a signed staging URL. Oxwire checks the declared length against
the configured minimum and maximum before it signs the exact `Content-Length`
of the PUT. The browser adds
that header itself. Oxwire checks the stored object's size and detects its
type again before retaining it. S3 previews go through Oxwire by default.

Set a bucket lifecycle rule on the dedicated temporary prefix
(`oxwire-tmp/` by default), including its `incoming/` subdirectory.
A file the browser never finalizes may stay in the bucket until that rule
expires it. Use `oxwire:configure-s3-upload-cleanup` to install the
recommended policy without replacing unrelated rules. It expires
objects and noncurrent versions after one day and aborts incomplete
multipart uploads after one day. Keep permanent files outside that prefix.

## Provider preview URLs

The optional signer gets the Laravel storage disk, a verified object key,
the original filename and the requested expiration. Install it on the provider.

```rust
use oxwire::OxwireServiceProvider;

let provider = OxwireServiceProvider::default().preview_signer(|file| async move {
    if file.disk_name != "assets-s3" {
        return Ok(None);
    }
    file.disk.temporary_url(&file.key, file.expires_at).await.map(Some)
});
```

The browser still requests the signed Oxwire URL first. Oxwire checks the
file and session, then redirects to the provider URL. Return `None` to
keep the built-in response. The provider URL is a bearer URL, so keep its
lifetime within the supplied expiry and use a private backend that serves
a safe MIME type and disposition. SVG and other active content are always
served by Oxwire as attachments instead.

Laravel for Rust 0.2 has no GCS storage disk. The callback can sign URLs
on a custom gateway that can read the validated object, but does not add
a GCS upload or storage driver. The framework's built-in temporary URL
signer does not support a per-URL Content-Disposition override.

The preview allow-list, limits, throttle and URL lifetime are in
[configuration](configuration.md). See [security](security.md) for
disk and file handling.
