{
  description = "lichen: a graphical greetd greeter in the style of bark";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    # gpui needs a newer rustc than nixpkgs ships yet.
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
      ...
    }:
    let
      lib = nixpkgs.lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = lib.genAttrs systems;

      pkgsFor =
        system:
        import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
        };

      # GPUI loads these with dlopen at runtime.
      runtimeLibs =
        pkgs: with pkgs; [
          wayland
          libxkbcommon
          vulkan-loader
        ];

      lichenFor =
        pkgs:
        let
          rust = pkgs.rust-bin.stable.latest.minimal;
          rustPlatform = pkgs.makeRustPlatform {
            cargo = rust;
            rustc = rust;
          };
        in
        rustPlatform.buildRustPackage {
          pname = "lichen";
          version = (lib.importTOML ./Cargo.toml).package.version;
          meta = {
            description = "A graphical greetd greeter in the style of bark";
            mainProgram = "lichen";
            license = lib.licenses.gpl3Only;
            platforms = systems;
          };

          src = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./src
            ];
          };
          cargoLock.lockFile = ./Cargo.lock;

          nativeBuildInputs = with pkgs; [ pkg-config ];
          # The clock tests read named time zones.
          nativeCheckInputs = [ pkgs.tzdata ];
          preCheck = "export TZDIR=${pkgs.tzdata}/share/zoneinfo";
          buildInputs = with pkgs; [
            wayland
            libxkbcommon
            vulkan-loader
            fontconfig
            freetype
          ];

          # GPUI loads wayland, xkbcommon and vulkan with dlopen at runtime,
          # so they have to be on the binary's runpath.
          postFixup = ''
            patchelf --add-rpath ${lib.makeLibraryPath (runtimeLibs pkgs)} $out/bin/lichen
          '';
        };
    in
    {
      nixosModules.default = import ./nix/module.nix {
        packageFor = pkgs: self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      };

      # `nix run .#vm`, or build `nixosConfigurations.vm-<system>` directly.
      nixosConfigurations = lib.genAttrs' systems (
        system:
        lib.nameValuePair "vm-${system}" (
          lib.nixosSystem {
            modules = [
              self.nixosModules.default
              ./nix/vm.nix
              { nixpkgs.hostPlatform = system; }
            ];
          }
        )
      );

      apps = forAllSystems (system: {
        vm = {
          type = "app";
          program = "${self.nixosConfigurations."vm-${system}".config.system.build.vm}/bin/run-lichen-vm-vm";
          meta.description = "A throwaway NixOS VM with lichen under greetd";
        };
      });

      checks = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
        in
        {
          package = self.packages.${system}.default;
          vm-login = import ./nix/test.nix {
            inherit pkgs;
            module = self.nixosModules.default;
          };
        }
      );

      packages = forAllSystems (
        system:
        let
          lichen = lichenFor (pkgsFor system);
        in
        {
          inherit lichen;
          default = lichen;
        }
      );

      devShells = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
          rust = pkgs.rust-bin.stable.latest.default.override {
            extensions = [
              "clippy"
              "rustfmt"
              "rust-analyzer"
              "rust-src"
            ];
          };
        in
        {
          default = pkgs.mkShell {
            packages = [
              rust
            ]
            ++ (with pkgs; [
              pkg-config
              fontconfig
              freetype
              aporetic
              nixfmt
            ])
            ++ runtimeLibs pkgs;

            LD_LIBRARY_PATH = lib.makeLibraryPath (runtimeLibs pkgs);
            TZDIR = "${pkgs.tzdata}/share/zoneinfo";
          };
        }
      );

      formatter = forAllSystems (system: (pkgsFor system).nixfmt);
    };
}
