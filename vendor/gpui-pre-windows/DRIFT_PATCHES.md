# Local GPUI Windows patch

This crate is based on `gpui-pre-windows` 0.3.8, the Zed snapshot at commit
`279fe070bb389b79652e52065b2f001edcc0b11b` recorded in `Cargo.toml`.

Drift preserves `VK_NUMPAD*` and numpad operator identity in
`src/events.rs::parse_immutable`. The typed character remains in GPUI's
separate `key_char` field, so number-pad keys still type digits in text inputs
while shortcut capture can distinguish them from the top number row.

The Windows `IDropTarget` also accepts virtual files supplied through
`FileGroupDescriptorW`/`FileContents`. It stages traversal-checked paths in a
Drift-owned temporary cache, reads IStream or HGLOBAL content only after an
actual drop, checks declared sizes, preserves modified times, removes canceled
sessions, and retains committed paths until Drift finishes a transfer or the
seven-day cache expiry. This extends the upstream `CF_HDROP` handling without
changing GPUI's `ExternalPaths` event contract.

When updating GPUI, reapply the numpad mapping only if the upstream Windows
event path still collapses virtual-key identity before dispatch. Recheck
virtual-file formats and cleanup ownership if GPUI changes its drop-target or
`ExternalPaths` contract.
