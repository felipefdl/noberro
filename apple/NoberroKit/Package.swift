// swift-tools-version: 6.4
import PackageDescription

let strict: [SwiftSetting] = [
  .treatAllWarnings(as: .error)
]

let tailcat = Target.Dependency.product(
  name: "Tailcat", package: "tailcat-rust", condition: .when(platforms: [.iOS, .macOS]))

let package = Package(
  name: "NoberroKit",
  platforms: [.iOS(.v27), .watchOS(.v27), .macOS(.v27)],
  products: [
    .library(name: "NoberroKit", targets: ["NoberroKit"])
  ],
  dependencies: [
    .package(url: "https://github.com/rcanoff/tailcat-rust.git", exact: "0.2.1")
  ],
  targets: [
    .target(
      name: "NoberroKit",
      dependencies: ["COpus", "COpusControl", tailcat],
      swiftSettings: strict
    ),
    // The variadic `opus_*_ctl` calls, which Swift cannot make, as plain functions.
    .target(name: "COpusControl", dependencies: ["COpus"], cSettings: [.treatAllWarnings(as: .error)]),
    // libopus, vendored by `apple/scripts/vendor-opus.sh` (version in COpus/VERSION). The defines are what its
    // configure writes to config.h for a floating-point build with the defaults: hardening on, no DNN features, no
    // SIMD, so the same C runs on every platform.
    .target(
      name: "COpus",
      exclude: ["COPYING", "VERSION"],
      cSettings: [
        .headerSearchPath("."),
        .headerSearchPath("celt"),
        .headerSearchPath("silk"),
        .headerSearchPath("silk/float"),
        .define("OPUS_BUILD"),
        .define("FLOATING_POINT"),
        .define("VAR_ARRAYS", to: "1"),
        .define("ENABLE_HARDENING", to: "1"),
        .define("HAVE_LRINT", to: "1"),
        .define("HAVE_LRINTF", to: "1"),
        .define("HAVE_STDINT_H", to: "1"),
        .define("HAVE_STDLIB_H", to: "1"),
        .define("HAVE_STRING_H", to: "1"),
        .define("HAVE_UNISTD_H", to: "1"),
      ]
    ),
    .testTarget(name: "NoberroKitTests", dependencies: ["NoberroKit", tailcat], swiftSettings: strict),
  ],
  swiftLanguageModes: [.v6]
)
