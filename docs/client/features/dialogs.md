# Dialogs

A dialog asks the user something the client can't go on without: a confirmation before something that is hard
to undo, a password, or an error that needs acknowledging. **P1**

Inline prompts stay where they work better: the paste confirmation above the input line and the settings
panel's "unsaved changes" strip are deliberately not modal, so the user can still see what they are about.

## Behaviour

- **Modal:** a dimmed backdrop over the whole window, the dialog centred on it. Nothing behind it reacts to the
  mouse or keyboard until it is closed. Dialogs appear above the settings panel.
- **One at a time:** further dialogs wait in a queue and appear in order.
- **Contents:** a title, a message, optionally a few input fields, and buttons.
- **Buttons** each have a role:
  - *default*: pressed by **Enter**, drawn as the primary button;
  - *cancel*: pressed by **Escape**; a dialog without one can't be dismissed with Escape;
  - *destructive*: drawn in the error colour and **never** the default, so Enter can't trigger it by accident;
  - others: only by mouse.
- **Fields:** text or password. Password fields are masked, with a show/hide toggle. The first field has the
  focus when the dialog opens.
- **Checks that can fail** (a wrong master password, a password and its repetition that differ) keep the dialog
  open and show the error inside it.
- **Slow checks** (deriving a key from a password takes a moment on purpose) run in the background. Meanwhile the
  buttons are disabled and the dialog says it is working.
- When the dialog closes, the focus returns to where it was.

## Uses

| Dialog | Spec |
|---|---|
| Master password at start, with Skip | [storage](../configuration/storage.md#unlocking) |
| Set or change the master password | [storage](../configuration/storage.md#unlocking) |
| Moving passwords between stores, the plain-text warning | [storage](../configuration/storage.md#moving-between-stores) |
| Passwords left in another store | [storage](../configuration/storage.md#leftovers) |
| Portable folder can't be written | [storage](../configuration/storage.md#portable-mode) |
