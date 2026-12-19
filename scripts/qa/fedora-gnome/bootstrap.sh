#!/usr/bin/env bash
set -euo pipefail
dnf -y install gdm gnome-shell gnome-session gnome-settings-daemon gnome-control-center \
  gnome-keyring gnome-keyring-pam xdg-desktop-portal-gnome pipewire pipewire-pulseaudio \
  wireplumber mesa-dri-drivers mesa-vulkan-drivers python3-pyatspi python3-gobject \
  python3-dbus wl-clipboard dbus-tools alsa-utils pulseaudio-utils /home/qa/invid.rpm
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
for i in {1..120}; do
  if test -S /run/user/1000/wayland-0; then break; fi
  sleep 2
done
test -S /run/user/1000/wayland-0
runuser -u qa -- env XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus \
  gsettings set org.gnome.desktop.session idle-delay 0
runuser -u qa -- env XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus \
  gsettings set org.gnome.desktop.screensaver lock-enabled false
runuser -u qa -- env XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus \
  gsettings set org.gnome.desktop.interface toolkit-accessibility true
echo 'GNOME Wayland guest ready'
