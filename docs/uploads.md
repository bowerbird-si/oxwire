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
`store_as`, choose the path and name on the server. Use `temporary_url`
for a signed preview URL after the upload finishes. Render that URL in
`src`; do not render the original filename as HTML. See the demo avatar.

## Local disk

Set `temporary_file_upload.disk` to a private Laravel disk, or leave
it unset to use Laravel's default disk. Local uploads go through
Oxwire's signed multipart route. Run `oxwire:clean-uploads` from your
app's console on a schedule to remove expired temporary files.

## Direct S3 uploads

Enable Oxwire's `s3` feature, register a private S3 disk in Laravel,
and select it as the temporary upload disk. Allow PUT from your site's
origin in the bucket's CORS settings. The browser uploads one file at a
time to a signed staging URL. Oxwire checks the object against byte and
file rules before retaining it. S3 previews still go through Oxwire.
Use the `oxwire:configure-s3-upload-cleanup` console command to set up bucket
expiration for the temporary prefix.

The preview allow-list, limits, throttle and URL lifetime are in
[configuration](configuration.md). See [security](security.md) for
disk and file handling.
