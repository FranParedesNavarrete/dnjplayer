# dnjplayer v1.6.0

Watch together with rooms, resume any queue after closing the app, and a long list of
fixes. macOS.

### ✨ New

- **Rooms: watch the same episode at the same time (beta).** Open **Room** in the
  sidebar, create a room and send the invitation to someone. When they join and you
  accept, whatever you play is opened on their side too, and play, pause, seeking and
  episode changes all follow you. There is no countdown and no "3, 2, 1, play": the app
  keeps both players in step on its own.

  - Each person plays **their own copy from their own Mega account**. The app finds the
    same file on the other side by its exact size and name, so you never share your
    account or your links. If it finds more than one candidate it asks which one.
  - Volume, audio and subtitle tracks, picture adjustments and Anime4K stay personal.
  - By default guests can pause and resume, but only the host seeks. The host can
    change that from the room page, and can accept, reject or remove people.
  - Up to 4 guests. Local files can't be shared in a room, only Mega content.
  - The connection is peer to peer. Rooms are a beta: tell us how they work across
    different networks.

- **Every queue is saved, and you can resume it.** Pick several episodes and the queue
  is kept in **Queue → Recent queues**. If you close the app, or it closes on its own,
  halfway through, press **Resume** and it continues on the same episode at the same
  minute. You can also start from any episode of a saved queue, or delete old ones.

- **Favorites are easier to use.** The heart now sits inside each folder's row, always
  visible on favorites, and you can add or remove several folders at once from the
  selection bar. The **F** key toggles the selected folder. Favorites are now for
  folders (a series), not single episodes.

### 🐛 Fixes

- **Volume and mute react at once.** With some USB sound cards, changing the volume or
  muting took one or two seconds to be heard. They now apply immediately.
- **The Dock icon stays dnjplayer's.** It no longer turns into the video engine's logo
  when an episode starts or when you enter full screen, and the engine's window no
  longer shows up as a separate entry in the Dock menu.
- **Going back to a folder keeps your place.** Both in Mega and in local files, going
  back to the parent folder, or returning from the player, puts you where you were in
  the list instead of at the top.
- **Next, previous and the queue are more reliable.** Pressing next several times in a
  row no longer skips the wrong number of episodes, and a failed load leaves the queue
  where it was and tells you why.
- **Clearer errors.** Failures that used to be silent now show a message you can expand
  for details, and a slow MEGAcmd start is no longer reported as "MEGAcmd not
  installed".

### 📝 Notes

- The app is a little smaller: unused components were removed.
