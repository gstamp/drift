# Nextcloud and WebDAV server accounts

Drift shows each configured Nextcloud or generic WebDAV account as a portable device with one `Files` storage. The device layer is the same one used for phones, so server folders take part in normal panel navigation, previews and transfers.

## What is supported

- Browsing folders and reading files.
- Uploading files. Small files and spooled plain-WebDAV files use one `PUT` with `If-None-Match: *`; large Nextcloud uploads use chunked upload v2, whose staged chunk `PUT`s carry no precondition and whose final `MOVE` uses `Overwrite: F` to refuse an existing destination.
- Creating folders, renaming, moving, copying and deleting.
- Nextcloud sign-in (browser flow or app password) and quota reporting.
- Plain WebDAV servers, including servers that do not provide Nextcloud extensions.

Nextcloud accounts get chunked uploads and quota from the ownCloud/Nextcloud properties Drift requests in `PROPFIND`. Generic WebDAV accounts fall back to standard WebDAV properties and a single `PUT`.

## Conflict detection

Drift never creates a file over an existing server item: small and spooled uploads send `If-None-Match: *`, chunked Nextcloud uploads finish with a `MOVE` using `Overwrite: F`, and copies and moves send `Overwrite: F`.

Replacing an existing server file from a copy or upload uses a write-then-swap sequence so a failed or cancelled upload cannot damage the old file:

1. List the destination folder and remember its strong ETags.
2. Write the new copy under a temporary name.
3. Delete the old item with `If-Match: <etag from the listing>`.
4. Rename the temporary copy to the original name with `Overwrite: F`.

If the old item changed on the server after it was listed, step 3 is refused with HTTP 412 and Drift reports that the item changed on the server, attempts to remove the temporary copy (reporting any cleanup failure) and leaves the old item untouched. If something appears at the name before step 4, the move is refused instead of overwriting it.

Replacing a folder with a file uses the folder's collection ETag. Some WebDAV servers do not change a collection's ETag when a descendant changes, so concurrent edits inside a folder that is being replaced are only detected on servers that do reflect them in the collection ETag.

A same-device move that replaces an existing server item is different: it deletes the existing destination (with the same ETag check) and then moves the source into place. If that move then fails, the old destination has already been deleted.

Weak ETags (`W/"..."`) are not sent with `If-Match`, because HTTP requires strong comparison for that precondition and a weak tag can never match. Items with weak ETags and servers that omit ETags get unconditional deletes, so concurrent edits cannot be detected on those servers.

Deleting an item directly from a panel is not version-checked; it deletes the path the user selected. ETag checks protect replacements and updates where Drift would otherwise overwrite newer server data.

## Deliberate limitations

### WebDAV locking (`LOCK`/`UNLOCK`)

Drift does not take WebDAV locks. ETag preconditions cover its own replace path without needing to create, refresh and release locks, and locks introduce server-specific timeout and stale-lock recovery problems. If a requested item is already locked, the server's 423 answer is shown as a "locked on the server" error.

### Nextcloud trash, versions and sharing

Nextcloud's deleted-files restore, file version history and share-link management are not exposed in Drift. They are Nextcloud-specific APIs and UI that do not fit the generic portable-device file manager model. Deletes may still land in Nextcloud's trash when the server is configured to keep deleted files there; restore, versions and sharing are left to Nextcloud's own web or desktop clients.
