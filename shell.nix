# Development shell: nix-shell (or nix develop --file shell.nix)
{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  packages = with pkgs; [
    cmake ninja pkg-config gcc clang-tools
    rtl-sdr-librtlsdr mosquitto
    readsb rtl_433
    lcov gitleaks
    (python3.withPackages (p: [ p.numpy ]))
  ];
}
