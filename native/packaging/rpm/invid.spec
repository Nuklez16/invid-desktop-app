%global debug_package %{nil}
%global _build_id_links none
# Preserve the exact input executable for signature and extraction checks.
%global __os_install_post %{nil}
Name: invid-desktop
Version: 1.1.0~dev1
Release: 1
Summary: Native Invid Desktop development build
License: LicenseRef-Proprietary
URL: https://invid.au
ExclusiveArch: x86_64
Source0: invid-shell
Source1: au.invid.desktop.desktop
Source2: invid-desktop-app.png
Requires: fontconfig, vulkan-loader, libwayland-client, libX11
Requires(pre): rpm

%description
Unsigned development build for local packaging and upgrade tests.

%install
install -Dm755 "%{SOURCE0}" "%{buildroot}/usr/bin/invid-desktop-app"
install -Dm644 "%{SOURCE1}" "%{buildroot}/usr/share/applications/au.invid.desktop.desktop"
install -Dm644 "%{SOURCE2}" "%{buildroot}/usr/share/icons/hicolor/256x256/apps/invid-desktop-app.png"

%pre
set -eu
if [ "$1" -gt 1 ]; then
    installed=$(rpm -q --qf '%%{EVR}\n' invid-desktop) || exit 1
    case "$installed" in
        ''|*[!0-9a-zA-Z.~:+_-]*) echo "Cannot identify installed Invid version." >&2; exit 1 ;;
    esac
    compare() {
        rpm --eval "%%{lua:print(rpm.vercmp('$installed', '$1'))}"
    }
    case "$(compare 1.0.0)" in
        0|1) ;;
        *) echo "Install and run the Invid Desktop 1.0.0 bridge first." >&2; exit 1 ;;
    esac
    case "$(compare '%{version}-%{release}')" in
        -1|0) ;;
        *) echo "Invid Desktop downgrade refused." >&2; exit 1 ;;
    esac
fi

%files
/usr/bin/invid-desktop-app
/usr/share/applications/au.invid.desktop.desktop
/usr/share/icons/hicolor/256x256/apps/invid-desktop-app.png
