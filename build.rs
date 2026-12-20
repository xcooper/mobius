fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto");
    // protox is a pure-Rust protobuf compiler, so building needs no `protoc`.
    let descriptors = protox::compile(["mobius/v1/mobius.proto"], ["proto"])?;
    tonic_prost_build::configure().compile_fds(descriptors)?;
    Ok(())
}
