#!/usr/bin/env bash
set -euo pipefail
trap 'journalctl -b -u gdm --no-pager -n 80; journalctl -b _COMM=gnome-shell --no-pager -n 80' ERR
dnf -y install gdm gnome-shell gnome-session gnome-session-wayland-session gnome-settings-daemon gnome-control-center \
  gnome-keyring gnome-keyring-pam xdg-desktop-portal-gnome pipewire pipewire-pulseaudio \
  wireplumber mesa-dri-drivers mesa-vulkan-drivers python3-pyatspi python3-gobject \
  python3-dbus wl-clipboard dbus-tools dbus-daemon alsa-utils pulseaudio-utils /home/qa/invid.rpm
mkdir -p /etc/gdm
cat >/etc/gdm/custom.conf <<'EOF'
[daemon]
WaylandEnable=true
AutomaticLoginEnable=true
AutomaticLogin=qa
EOF
mkdir -p /var/lib/AccountsService/users
cat >/var/lib/AccountsService/users/qa <<'EOF'
[User]
Session=gnome
XSession=gnome
SystemAccount=false
EOF
systemctl set-default graphical.target
systemctl enable --now gdm
qa_runtime="/run/user/$(id -u qa)"
for i in {1..120}; do
  if test -n "$(find "$qa_runtime" -maxdepth 1 -type s -name 'wayland-*' -print -quit 2>/dev/null)"; then break; fi
  sleep 2
done
test -n "$(find "$qa_runtime" -maxdepth 1 -type s -name 'wayland-*' -print -quit)"
runuser -u qa -- env XDG_RUNTIME_DIR="$qa_runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$qa_runtime/bus" \
  gsettings set org.gnome.desktop.session idle-delay 0
runuser -u qa -- env XDG_RUNTIME_DIR="$qa_runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$qa_runtime/bus" \
  gsettings set org.gnome.desktop.screensaver lock-enabled false
runuser -u qa -- env XDG_RUNTIME_DIR="$qa_runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$qa_runtime/bus" \
  gsettings set org.gnome.desktop.interface toolkit-accessibility true
runuser -u qa -- env XDG_RUNTIME_DIR="$qa_runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$qa_runtime/bus" \
  systemctl --user enable --now pipewire.socket pipewire-pulse.socket wireplumber.service
echo 'GNOME Wayland guest ready'
