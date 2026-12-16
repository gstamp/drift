# Drift

Drift is a Windows file manager for browsing and changing files across local, removable, and network locations.

## Language

**Listing refresh**:
Replacing a displayed folder listing with the current filesystem entries while retaining the user's location and relevant row-based state.

**File-operation completion**:
Turning filesystem reports into user-facing status, recovery details, retry state, and undo/redo history updates.

**Mutation impact**:
An operation's account of listing changes: confirmed no change, known affected folders and successful path moves, or effects that could not be identified.

**Native path**:
A path spelled for Windows file APIs so it can exceed the legacy length limit, including verbatim and UNC forms. Callers pass native paths to file APIs by default.

**Shell path**:
A path spelled for Windows shell APIs, which resolve items and their display names rather than raw file handles.

**Operation lifecycle**:
The module that takes a file operation from submission through queueing, conflict answers, and retry to a finished outcome. The window submits requests and applies outcomes; it does not run operations itself.

**Operation outcome**:
The finished result of one file operation: status, message, mutation impact, recovery details, and any follow-ups the window applies (history, pending transfer, reveal, clipboard).

**Rename batch result**:
The result of committing a batch rename in a rename session. It is not an operation outcome.

**Tab transfer result**:
The result of moving a tab between panels or windows. It is not an operation outcome.

**File name rules**:
The Windows rules that decide whether a typed name can be a file or folder name: reserved characters, trailing spaces or periods, length, and reserved device names.
_Avoid_: name validation

**Name prompt**:
A request for a new name, either renaming an item or creating a folder or file, in a folder or on a portable device.

**Details column**:
One column of the details view. The set, order, widths and visibility of details columns are user preferences.

**Directory stamp**:
A fingerprint of a folder's entries, used to tell that the folder's listing has changed on disk and needs a listing refresh.

**Drop effect**:
What a drop will do to the dragged items, copy or move, chosen from the modifiers held during the drag and the drag source's default.

**Command**:
A user-invocable thing with a stable id, such as `file.copy`. A command can appear in the command palette, carry bindings, and be marked as a quick command.

**Command palette**:
The searchable list the user opens to run a command.

**Quick command**:
A command the user has marked as a favorite, shown in the quick commands popup.

**Binding**:
The keystroke text assigned to a command. A binding may hold several shortcut aliases and shortcut sequences.

**Shortcut alias**:
One of the alternatives in a binding, so a command answers to more than one keystroke, such as `ctrl-c` and `ctrl-insert`.

**Shortcut sequence**:
A binding of two or more keystrokes pressed in order within the sequence timeout, such as `ctrl-k, f5`.

**Shortcut conflict**:
Two bindings that could both claim the same keystroke or sequence, including a sequence whose first stroke is another command's binding.

**Keymap**:
The bindings for all commands: the defaults, with the user's saved bindings applied over them.

**Layout plan**:
The window-free result of rebuilding a saved layout: the panel tree, starting paths, restored tab snapshots and normalized column settings. The window applies a layout plan by creating panels and entities; planning itself never touches the window or disk.
