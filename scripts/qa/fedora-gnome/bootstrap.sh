#!/usr/bin/env bash
set -euo pipefail
trap 'journalctl -b -u gdm --no-pager -n 80; journalctl -b _COMM=gnome-shell --no-pager -n 80' ERR
dnf -y install gdm gnome-shell gnome-session gnome-session-wayland-session gnome-settings-daemon gnome-control-center \
  gnome-keyring gnome-keyring-pam xdg-desktop-portal-gnome pipewire pipewire-pulseaudio \
  wireplumber mesa-dri-drivers mesa-vulkan-drivers python3-pyatspi python3-gobject \
  python3-dbus wl-clipboard dbus-tools dbus-daemon alsa-utils pulseaudio-utils minisign /home/qa/invid.rpm
mkdir -p /etc/gdm
cat >/etc/gdm/custom.conf <<'EOF'
[daemon]
WaylandEnable=true
AutomaticLoginEnable=false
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
echo 'GDM ready for the disposable QA user'
