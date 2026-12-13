#!/bin/sh
resolute_profile_path=/etc/apparmor.d/resolute
resolute_apparmor_enabled_file="${resolute_apparmor_enabled_file:-/sys/module/apparmor/parameters/enabled}"
resolute_apparmor_profiles_file="${resolute_apparmor_profiles_file:-/sys/kernel/security/apparmor/profiles}"
resolute_landlock_said() {
    if resolute doctor --landlock >/dev/null 2>&1; then resolute_landlock=0; else resolute_landlock=$?; fi
    case $resolute_landlock in
        0) echo "Landlock remains in force." ;;
        6) echo "This kernel has no Landlock that confines tool files either, so tools are confined only if this host lets unprivileged user namespaces run without the profile; resolute doctor says which holds." ;;
        *) echo "Whether Landlock still confines tool files here could not be read; resolute doctor says what holds." ;;
    esac
}
resolute_profile_install() {
    case "$(cat "$resolute_apparmor_enabled_file" 2>/dev/null)" in
        Y*) ;;
        *) echo "No AppArmor profile was installed: this kernel is not running AppArmor, so nothing here would load one."; return 0 ;;
    esac
    install -D -m 0644 "$1" "$resolute_profile_path" || return 1
    if command -v apparmor_parser >/dev/null 2>&1; then
        apparmor_parser -r "$resolute_profile_path" || {
            rm -f "$resolute_profile_path"
            if [ -e "$resolute_apparmor_profiles_file" ]; then
                echo "The AppArmor profile could not be loaded, so it was not left in /etc/apparmor.d. $(resolute_landlock_said) The administrator can install an AppArmor version that supports user namespaces (4.0 or later) and reinstall the package." >&2
            else
                echo "The AppArmor profile could not be loaded, so it was not left in /etc/apparmor.d: this system has no AppArmor kernel interface at ${resolute_apparmor_profiles_file%/*}, as inside a container. $(resolute_landlock_said)" >&2
            fi
            return 1
        }
    else
        echo "The AppArmor profile is installed but not loaded. $(resolute_landlock_said) The administrator can install apparmor and run apparmor_parser -r /etc/apparmor.d/resolute." >&2
        return 1
    fi
}
resolute_profile_remove() {
    if [ -f "$resolute_profile_path" ]; then
        if command -v apparmor_parser >/dev/null 2>&1 && grep -q '^resolute ' "$resolute_apparmor_profiles_file" 2>/dev/null; then
            apparmor_parser -R "$resolute_profile_path" || echo "The loaded AppArmor profile could not be unloaded, so it stays in force until the next boot. Nothing else of it remains." >&2
        fi
        rm -f "$resolute_profile_path"
        rmdir "${resolute_profile_path%/*}" 2>/dev/null || true
    fi
}
