# Development shell: nix-shell (or nix develop --file shell.nix)
{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  packages = with pkgs; [
    cargo rustc clippy rustfmt cargo-llvm-cov llvmPackages_latest.llvm
    pkg-config rtl-sdr-librtlsdr
    readsb rtl_433 mosquitto curl
    gitleaks
    (python3.withPackages (p: [ p.numpy ]))
  ];
  shellHook = ''
    export RTLSDR_LIB_DIR=${pkgs.rtl-sdr-librtlsdr}/lib
    export LLVM_COV=${pkgs.llvmPackages_latest.llvm}/bin/llvm-cov
    export LLVM_PROFDATA=${pkgs.llvmPackages_latest.llvm}/bin/llvm-profdata
  '';
}
