//! The compositor that draws, together with the real session manager and real
//! client code.  Only the headset is made up; everything is drawn by
//! Microsoft's software renderer unless a test says otherwise.

#![cfg(windows)]

mod common;
mod loading;
mod places;
mod programs;
mod trouble;
mod view;
