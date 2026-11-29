//! The engine's only execution and clock dependency. Browser tasks never cross threads.
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

#[cfg(target_arch = "wasm32")]
pub use std::rc::Rc as Shared;
#[cfg(not(target_arch = "wasm32"))]
pub use std::sync::Arc as Shared;

#[cfg(not(target_arch = "wasm32"))]
pub use tokio::time::{Instant, sleep, timeout};
#[cfg(target_arch = "wasm32")]
pub use web_time::Instant;

#[cfg(not(target_arch = "wasm32"))]
pub type TaskFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
#[cfg(target_arch = "wasm32")]
pub type TaskFuture<T> = Pin<Box<dyn Future<Output = T> + 'static>>;

#[cfg(not(target_arch = "wasm32"))]
pub fn boxed<T>(future: impl Future<Output = T> + Send + 'static) -> TaskFuture<T> {
	Box::pin(future)
}
#[cfg(target_arch = "wasm32")]
pub fn boxed<T>(future: impl Future<Output = T> + 'static) -> TaskFuture<T> {
	Box::pin(future)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn spawn(future: impl Future<Output = ()> + Send + 'static) {
	tokio::spawn(future);
}
#[cfg(target_arch = "wasm32")]
pub fn spawn(future: impl Future<Output = ()> + 'static) {
	wasm_bindgen_futures::spawn_local(future);
}

#[cfg(not(target_arch = "wasm32"))]
pub fn interval(duration: Duration) -> tokio::time::Interval {
	let mut interval = tokio::time::interval(duration);
	interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
	interval
}

#[cfg(target_arch = "wasm32")]
pub async fn sleep(duration: Duration) {
	gloo_timers::future::TimeoutFuture::new(duration.as_millis().min(u32::MAX as u128) as u32).await;
}

#[cfg(target_arch = "wasm32")]
pub async fn timeout<F: Future>(duration: Duration, future: F) -> Result<F::Output, &'static str> {
	use futures::future::{Either, select};
	match select(Box::pin(future), Box::pin(sleep(duration))).await {
		Either::Left((result, _)) => Ok(result),
		Either::Right(_) => Err("operation timed out"),
	}
}

#[cfg(target_arch = "wasm32")]
pub struct Interval {
	period: Duration,
	next: Instant,
}
#[cfg(target_arch = "wasm32")]
pub fn interval(period: Duration) -> Interval {
	Interval {
		period,
		next: Instant::now(),
	}
}
#[cfg(target_arch = "wasm32")]
impl Interval {
	pub async fn tick(&mut self) {
		sleep(self.next.saturating_duration_since(Instant::now())).await;
		self.next = Instant::now() + self.period;
	}
}
