#!/bin/sh

pinned_rust() {
    sed -n 's/^FROM rust:\([0-9][0-9]*\.[0-9][0-9]*\).*/\1/p' "$1" | head -n 1
}

host_rust() {
    rustc --version 2>/dev/null | sed -n 's/^rustc \([0-9][0-9]*\.[0-9][0-9]*\)\..*/\1/p'
}

assert_pinned_toolchain() {
    _image="$1"
    _pinned="$(pinned_rust "$_image")"
    [ -n "$_pinned" ] ||
        die "$_image names no Rust version on a FROM rust: line, so nothing says which toolchain a release is built with. Pin one there and commit it."
    _host="$(host_rust)"
    [ -n "$_host" ] ||
        die "rustc --version did not answer here, so which toolchain this release would be built with is unknown."
    [ "$_host" = "$_pinned" ] ||
        die "this host builds with Rust $_host and $_image pins Rust $_pinned. A release is built with the toolchain the pinned image names: install it (rustup toolchain install $_pinned) and build with it, or move the pin in $_image and commit that."
    say "Rust $_host, the version $_image pins"
}
