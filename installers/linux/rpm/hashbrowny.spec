Name:           hashbrowny
Version:        0.1.0
Release:        1%{?dist}
Summary:        Cross-platform scripting language and interactive shell in pure structured English
License:        MIT OR Apache-2.0
URL:            https://hashbrowny.sh

%description
Hashbrowny (hsb) is a cross-platform scripting language and interactive shell
written in pure structured English with full POSIX streaming pipeline parity,
job control, signal trapping, and Linux desktop launcher integration.

%install
mkdir -p %{buildroot}/usr/local/bin
mkdir -p %{buildroot}/usr/share/applications
mkdir -p %{buildroot}/usr/share/icons/hicolor/scalable/apps

install -m 0755 %{_sourcedir}/hsb %{buildroot}/usr/local/bin/hsb
install -m 0644 %{_sourcedir}/hashbrowny.desktop %{buildroot}/usr/share/applications/hashbrowny.desktop
install -m 0644 %{_sourcedir}/hashbrowny.svg %{buildroot}/usr/share/icons/hicolor/scalable/apps/hashbrowny.svg

%post
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi
if [ -f /etc/shells ] && ! grep -qx "/usr/local/bin/hsb" /etc/shells; then
    echo "/usr/local/bin/hsb" >> /etc/shells || true
fi

%files
/usr/local/bin/hsb
/usr/share/applications/hashbrowny.desktop
/usr/share/icons/hicolor/scalable/apps/hashbrowny.svg
