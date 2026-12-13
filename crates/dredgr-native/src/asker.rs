//! Runs written as straight-line code: a future that awaits the answer to each request it asks
//! through an [`Asker`], driven by the [`Run`] steps of an [`AsyncRun`] with no executor.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use dredgr_engine::login::Session;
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
    /// The code waits at a login another run of the indexer may have done meanwhile.
    login_due: bool,
    /// The session the driver gave instead of that login.
    adopted: Option<Session>,
    /// The code is logging in itself.
    logging_in: bool,
    /// The session the code's last login got, until the driver's run keeps it.
    logged_in: Option<Session>,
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

    /// A login that another run of the indexer may have done meanwhile
    /// ([`dredgr_engine::search::Run::login_due`]): `session` becomes the session that run got,
    /// or else the one `login` gets, emptied meanwhile (Prowlarr drops the old session's
    /// cookies before a login). `login`'s error is the run's.
    pub(crate) async fn log_in(
        &self,
        session: &mut Session,
        login: impl Future<Output = Result<Session, SearchError>>,
    ) -> Result<(), SearchError> {
        self.exchange().login_due = true;
        let adopted = std::future::poll_fn(|_| {
            let mut x = self.exchange();
            if x.login_due {
                return Poll::Pending;
            }
            let adopted = x.adopted.take();
            x.logging_in = adopted.is_none();
            Poll::Ready(adopted)
        })
        .await;
        if let Some(adopted) = adopted {
            *session = adopted;
            return Ok(());
        }
        session.clear();
        *session = login.await?;
        let mut x = self.exchange();
        x.logging_in = false;
        x.logged_in = Some(session.clone());
        Ok(())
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
    failed: bool,
    refusal: Option<String>,
    /// The session of the run's last login.
    session: Session,
}

impl<'a> AsyncRun<'a> {
    /// The run of the future `code` makes of its asker.
    pub(crate) fn new<F>(code: impl FnOnce(Asker) -> F) -> AsyncRun<'a>
    where
        F: Future<Output = Result<Outcome, SearchError>> + Send + 'a,
    {
        let asker = Asker::default();
        let mut run = AsyncRun {
            code: Box::pin(code(asker.clone())),
            asker,
            failed: false,
            refusal: None,
            session: Session::new(),
        };
        run.resume();
        run
    }

    fn resume(&mut self) {
        let poll = self.code.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        let mut x = self.asker.exchange();
        if let Some(session) = x.logged_in.take() {
            self.session = session;
        }
        if let Poll::Ready(output) = poll {
            self.failed = output.is_err();
            x.logging_in = false;
            self.refusal = x.refusal.take();
            x.output = Some(output);
        }
    }

    /// The next request, or the output once the code returned. A login that is due is the
    /// run's own.
    ///
    /// # Panics
    /// While answers are owed, or after the step that gave the output.
    pub(crate) fn step(&mut self) -> Step {
        if std::mem::take(&mut self.asker.exchange().login_due) {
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

    /// Whether the next step starts a login that another run may have done meanwhile.
    pub(crate) fn login_due(&self) -> bool {
        self.asker.exchange().login_due
    }

    /// Whether a login is due or under way.
    pub(crate) fn logging_in(&self) -> bool {
        let x = self.asker.exchange();
        x.login_due || x.logging_in
    }

    /// Instead of the login that is due, `session`, which another run logged in with.
    ///
    /// # Panics
    /// When no login is due.
    pub(crate) fn adopt_session(&mut self, session: Session) {
        {
            let mut x = self.asker.exchange();
            assert!(x.login_due, "adopt_session without a login due");
            x.login_due = false;
            x.adopted = Some(session);
        }
        self.resume();
    }

    /// The session of the run's last login (empty before one).
    pub(crate) fn session(&self) -> &Session {
        &self.session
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

    /// A run that logs in, then searches: it fails without a session.
    fn login_run() -> AsyncRun<'static> {
        AsyncRun::new(|asker| async move {
            let mut session = Session::new();
            let login = async {
                let mut got = Session::new();
                got.absorb(&asker.ask(get("login")).await.headers);
                Ok(got)
            };
            asker.log_in(&mut session, login).await?;
            let search = asker.ask(get("search")).await;
            if search.status == 200 && session.header().is_some() {
                Ok(Outcome::default())
            } else {
                Err(SearchError::Status(search.status))
            }
        })
    }

    #[test]
    fn a_login_due_is_the_runs_own_once_stepped() {
        let mut run = login_run();
        assert!(run.login_due() && run.logging_in(), "due before the first step");
        assert_eq!(url(run.step()), "login");
        assert!(!run.login_due() && run.logging_in());
        run.feed(Response { status: 200, headers: vec![("Set-Cookie".into(), "sid=1".into())], ..Response::default() });
        assert!(!run.logging_in(), "the login ended with its answer");
        assert_eq!(run.session().header().as_deref(), Some("sid=1"));
        assert_eq!(url(run.step()), "search");
        run.feed(answer(200));
        assert!(matches!(run.step(), Step::Done(Ok(_))));
    }

    #[test]
    fn an_adopted_session_takes_the_place_of_the_login() {
        let mut run = login_run();
        let mut other = Session::new();
        other.absorb(&[("Set-Cookie".into(), "sid=2".into())]);
        run.adopt_session(other);
        assert!(!run.login_due() && !run.logging_in());
        assert_eq!(url(run.step()), "search");
        run.feed(answer(200));
        assert!(matches!(run.step(), Step::Done(Ok(_))), "searched with the adopted session");
    }

    #[test]
    #[should_panic(expected = "adopt_session without a login due")]
    fn adopting_without_a_login_due_panics() {
        AsyncRun::new(|_| async { Ok(Outcome::default()) }).adopt_session(Session::new());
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
