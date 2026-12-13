//! Runs written as straight-line code: a future that awaits the answer to each request it asks
//! through an [`Asker`], driven by the [`Run`] steps of an [`AsyncRun`] with no executor.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use dredgr_engine::search::{Outcome, Request, Response, SearchError, Step};

/// What a run's code asked and was answered, between the code and the run's driver.
#[derive(Default)]
struct Exchange {
    /// Requests asked and not yet given to the driver: a step's, then those sent alongside it.
    asked: Vec<Request>,
    /// [`dredgr_engine::search::Run::alongside_spacing`] of `asked`.
    spacing: Duration,
    /// Answers fed so far to the requests last asked, in their order.
    answers: Vec<Response>,
    /// Answers still owed to the requests last asked.
    owed: usize,
    refusal: Option<String>,
    /// The code's output once it returned, until the step that gives it.
    output: Option<Result<Outcome, SearchError>>,
}

/// The handle a run's code asks its requests through.
#[derive(Clone, Default)]
pub(crate) struct Asker(Arc<Mutex<Exchange>>);

impl Asker {
    fn exchange(&self) -> MutexGuard<'_, Exchange> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The answer to `request`.
    pub(crate) async fn ask(&self, request: Request) -> Response {
        let mut answers = self.ask_together(vec![request], Duration::ZERO).await;
        answers.pop().expect("one answer to one request")
    }

    /// The answers to `requests`, in their order, sent at once: the site takes at least
    /// `spacing` per request ([`dredgr_engine::search::Run::alongside`]). None for none.
    pub(crate) async fn ask_together(&self, requests: Vec<Request>, spacing: Duration) -> Vec<Response> {
        {
            let mut x = self.exchange();
            x.owed = requests.len();
            x.asked = requests;
            x.spacing = spacing;
        }
        std::future::poll_fn(|_| {
            let mut x = self.exchange();
            if x.owed == 0 { Poll::Ready(std::mem::take(&mut x.answers)) } else { Poll::Pending }
        })
        .await
    }

    /// Why the indexer would be refused at its add ([`crate::NativeRun::refusal`]).
    pub(crate) fn refuse(&self, why: String) {
        self.exchange().refusal = Some(why);
    }
}

type Code<'a> = Pin<Box<dyn Future<Output = Result<Outcome, SearchError>> + Send + 'a>>;

/// A run whose code is a future over an [`Asker`]: each [`AsyncRun::step`] gives the request it
/// awaits, each [`AsyncRun::feed`] answers one, and its output ends the run.
pub(crate) struct AsyncRun<'a> {
    code: Code<'a>,
    asker: Asker,
    /// The code returned.
    done: bool,
    failed: bool,
    refusal: Option<String>,
}

impl<'a> AsyncRun<'a> {
    /// The run of the future `code` makes of its asker.
    pub(crate) fn new<F>(code: impl FnOnce(Asker) -> F) -> AsyncRun<'a>
    where
        F: Future<Output = Result<Outcome, SearchError>> + Send + 'a,
    {
        let asker = Asker::default();
        AsyncRun { code: Box::pin(code(asker.clone())), asker, done: false, failed: false, refusal: None }
    }

    fn resume(&mut self) {
        if let Poll::Ready(output) = self.code.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            let mut x = self.asker.exchange();
            (self.done, self.failed) = (true, output.is_err());
            self.refusal = x.refusal.take();
            x.output = Some(output);
        }
    }

    /// The next request, or the output once the code returned.
    ///
    /// # Panics
    /// While answers are owed, or after the step that gave the output.
    pub(crate) fn step(&mut self) -> Step {
        let fresh = !self.done && {
            let x = self.asker.exchange();
            x.asked.is_empty() && x.owed == 0
        };
        if fresh {
            self.resume();
        }
        let mut x = self.asker.exchange();
        if let Some(output) = x.output.take() {
            return Step::Done(output);
        }
        assert!(!x.asked.is_empty(), "a run stepped while its answers are owed");
        Step::Request(x.asked.remove(0))
    }

    /// The requests asked together with the one the last step gave.
    pub(crate) fn alongside(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.asker.exchange().asked)
    }

    pub(crate) fn alongside_spacing(&self) -> Duration {
        self.asker.exchange().spacing
    }

    /// The answer to the next request given out and not yet answered; the code goes on once
    /// all are answered.
    ///
    /// # Panics
    /// When no answer is owed.
    pub(crate) fn feed(&mut self, response: Response) {
        let answered = {
            let mut x = self.asker.exchange();
            assert!(x.owed > 0, "an answer nobody asked for");
            x.answers.push(response);
            x.owed -= 1;
            x.owed == 0
        };
        if answered {
            self.resume();
        }
    }

    /// Whether the code returned an error.
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    pub(crate) fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dredgr_engine::search::Method;

    fn get(url: &str) -> Request {
        Request { method: Method::Get, url: url.into(), headers: Vec::new(), body: None }
    }

    fn answer(status: u16) -> Response {
        Response { status, ..Response::default() }
    }

    fn url(step: Step) -> String {
        match step {
            Step::Request(r) => r.url,
            Step::Done(r) => panic!("done early: {r:?}"),
        }
    }

    #[test]
    fn steps_give_requests_in_order_and_end_with_the_output() {
        let mut run = AsyncRun::new(|asker| async move {
            let first = asker.ask(get("a")).await;
            let pair = asker.ask_together(vec![get("b"), get("c")], Duration::from_millis(5)).await;
            let none = asker.ask_together(Vec::new(), Duration::ZERO).await;
            assert!(none.is_empty());
            let statuses: Vec<u16> = std::iter::once(&first).chain(&pair).map(|r| r.status).collect();
            assert_eq!(statuses, [201, 202, 203]);
            asker.refuse("why".into());
            Err(SearchError::Status(500))
        });
        assert_eq!(url(run.step()), "a");
        assert!(run.alongside().is_empty());
        run.feed(answer(201));
        assert_eq!(url(run.step()), "b");
        assert_eq!(run.alongside().into_iter().map(|r| r.url).collect::<Vec<_>>(), ["c"]);
        assert_eq!(run.alongside_spacing(), Duration::from_millis(5));
        run.feed(answer(202));
        assert!(!run.failed(), "the code goes on only once both are answered");
        run.feed(answer(203));
        assert!(run.failed(), "the output is known once the last answer is fed");
        assert_eq!(run.refusal(), Some("why"));
        assert!(matches!(run.step(), Step::Done(Err(SearchError::Status(500)))));
    }

    #[test]
    fn a_run_that_asks_nothing_is_done_at_its_first_step() {
        let mut run = AsyncRun::new(|_| async { Ok(Outcome::default()) });
        assert!(matches!(run.step(), Step::Done(Ok(_))));
        assert!(!run.failed());
    }

    #[test]
    #[should_panic(expected = "an answer nobody asked for")]
    fn an_answer_nobody_asked_for_panics() {
        let mut run = AsyncRun::new(|asker| async move {
            asker.ask(get("a")).await;
            Ok(Outcome::default())
        });
        run.step();
        run.feed(answer(200));
        run.feed(answer(200));
    }

    #[test]
    #[should_panic(expected = "stepped while its answers are owed")]
    fn a_step_while_an_answer_is_owed_panics() {
        let mut run = AsyncRun::new(|asker| async move {
            asker.ask(get("a")).await;
            Ok(Outcome::default())
        });
        run.step();
        run.step();
    }
}
