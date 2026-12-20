//! The client-daemon protocol, generated from `proto/mobius/v1/mobius.proto`.

tonic::include_proto!("mobius.v1");

/// Metadata key that carries the daemon's token.
pub const TOKEN_HEADER: &str = "x-mobius-token";

/// Piped input can be large; gRPC's default limit is 4 MB.
pub const MAX_MESSAGE_SIZE: usize = 64 * 1024 * 1024;
