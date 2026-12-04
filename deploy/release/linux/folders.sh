#!/bin/sh
# Makes the place for chats' folders on Linux, /var/lib/6529-ai-folders:
# owned by root and the group 6529-ai-folders, setgid and mode 2770. The
# service's user ai6529 is in the group, and the unit lets the service
# write there and nowhere else outside its data folder. What anyone in the
# group makes there keeps the group. A default ACL gives the group read
# and write on what is made there whatever the maker's umask, so the
# service can change a folder a person made, and the person a file the
# service wrote; it needs setfacl, from the acl package, which the .deb
# recommends. Without setfacl it says so and how to add it. setup.sh runs
# it as root at each install and upgrade.
#
# With SUDO_USER set to a user other than root, the user who ran the
# install, it adds that user to the group too, which counts from their
# next login. The group reaches nothing else: never the sandbox helper's
# socket, which group ai6529 reaches. FOLDERS_ROOT, empty for the running
# system, goes before the folder's path; the tests set it.
set -eu

GROUP=6529-ai-folders
DIR="${FOLDERS_ROOT:-}/var/lib/6529-ai-folders"

log() { echo "6529 AI: $*"; }

if ! getent group "$GROUP" >/dev/null; then
  groupadd --system "$GROUP"
  log "made the group $GROUP, for chats' folders"
fi
usermod -a -G "$GROUP" ai6529
mkdir -p "$DIR"
chown root:"$GROUP" "$DIR"
chmod 2770 "$DIR"
if command -v setfacl >/dev/null 2>&1; then
  setfacl -m "g:$GROUP:rwx" -m "d:g:$GROUP:rwx" -m d:m::rwx "$DIR"
else
  log "setfacl is missing: it comes with the acl package. Until it is installed, a folder you make in /var/lib/6529-ai-folders gets your umask's mode, and with the usual umask 022 the service can't write in it. To set the place up with it: sudo apt install acl && sudo /opt/6529-ai/share/folders.sh"
fi

user="${SUDO_USER:-}"
if [ -n "$user" ] && [ "$user" != root ] && id "$user" >/dev/null 2>&1; then
  if ! id -nG "$user" | tr ' ' '\n' | grep -qx "$GROUP"; then
    usermod -a -G "$GROUP" "$user"
    log "added $user to the group $GROUP, so $user can work with chats' folders in /var/lib/6529-ai-folders; it counts from $user's next login"
  fi
fi
