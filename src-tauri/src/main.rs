// En Windows, sin consola detrás de la ventana.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod browser;
mod ipc;
mod model;
mod repository;
mod service;
mod store;

fn main() {
    app::run();
}
