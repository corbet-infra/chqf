//! czfs's integration tests: every scenario runs against recorded fixtures and
//! plans actions; nothing touches a pool or a filesystem.

mod attach;
mod cli;
mod common;
mod disks;
mod events_catalogue;
mod guard;
mod layout;
mod owner;
mod save;
mod schemas;
mod shape;
mod zfs;
mod zil;
