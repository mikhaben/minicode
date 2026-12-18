use super::checks::is_exited;
use super::*;

impl Suite<'_> {
    pub(super) async fn text_run(&mut self, fixture: TextRunFixture) -> Result<(), ContractError> {
        let case = Case::TextRun;
        let _cancel_on_return = fixture.request.cancel.clone().drop_guard();
        let Some(runner) = self.harness.text_runner() else {
            return Err(setup(
                case,
                "the fixture runs text, but the harness has no text runner".into(),
            ));
        };
        let (signals, mut received) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
        let drain = tokio::spawn(async move { while received.recv().await.is_some() {} });
        let ran = tokio::time::timeout(self.timeout, runner.run(fixture.request, signals));
        match ran.await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                drain.abort();
                return Err(setup(
                    case,
                    format!("the fixture's run failed: {error}; the case needs it to finish"),
                ));
            }
            Err(_) => {
                drain.abort();
                return Err(violation(
                    case,
                    Invariant::TextRunEnds,
                    format!("the run didn't return within {:?}", self.timeout),
                ));
            }
        }
        let mut drain = drain;
        if tokio::time::timeout(self.timeout, &mut drain)
            .await
            .is_err()
        {
            drain.abort();
            return Err(violation(
                case,
                Invariant::TextRunEnds,
                format!(
                    "its signals stayed open {:?} after the run returned",
                    self.timeout
                ),
            ));
        }
        self.check_gone(
            case,
            Invariant::TextRunEnds,
            None,
            fixture.fake_log.as_deref(),
        )
        .await
    }

    pub(super) async fn park(&mut self, fixture: Fixture) -> Result<(), ContractError> {
        let case = Case::Park;
        let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
        let input = prompt(&fixture, "contract park");
        let (session, process, mut stream) = self.open(case, fixture.request).await?.stream();
        self.submit_accepted(case, session.as_ref(), input).await?;
        self.settled(
            case,
            &mut stream,
            Invariant::TurnSettlesOnce,
            "an accepted submit",
        )
        .await?;
        let Ok(receipt) = tokio::time::timeout(self.timeout, session.park()).await else {
            return Err(violation(
                case,
                Invariant::ParkLeavesNoDescendant,
                format!("park didn't return within {:?}", self.timeout),
            ));
        };
        let exited = stream
            .wait(self.timeout, |seen| {
                seen.ended || seen.signals.iter().any(is_exited)
            })
            .await;
        if !exited {
            return Err(violation(
                case,
                Invariant::ParkLeavesNoDescendant,
                format!(
                    "park returned {receipt:?}, and no Exited came within {:?}",
                    self.timeout
                ),
            ));
        }
        self.check_gone(
            case,
            Invariant::ParkLeavesNoDescendant,
            process.as_ref(),
            fixture.fake_log.as_deref(),
        )
        .await?;
        drop(session);
        let ended = stream.wait(self.timeout, |seen| seen.ended).await;
        self.check_stream(case, &stream.signals(), ended, Some(1))
    }

    pub(super) async fn resume(&mut self, fixture: Fixture) -> Result<(), ContractError> {
        let case = Case::Resume;
        if fixture.request.resume.is_none() {
            return Err(setup(
                case,
                "the fixture opens no conversation to resume".into(),
            ));
        }
        let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
        let ran = self.one_turn(case, &fixture, "contract resume").await?;
        let settled = ran.signals.iter().filter(|s| is_settled(s)).count();
        if settled != 1 {
            return Err(violation(
                case,
                Invariant::NoSettleOnResume,
                format!(
                    "a resumed session with one accepted turn got {settled} TurnSettled: {:?}",
                    ran.signals
                ),
            ));
        }
        self.checked(Invariant::NoSettleOnResume);
        if ran.continuity != Continuity::Resumed {
            return Err(violation(
                case,
                Invariant::ContinuityReported,
                format!(
                    "a session that resumed its conversation reported {:?}",
                    ran.continuity
                ),
            ));
        }
        self.check_stream(case, &ran.signals, ran.ended, Some(1))?;
        self.check_gone(
            case,
            Invariant::CloseLeavesNoDescendant,
            ran.process.as_ref(),
            fixture.fake_log.as_deref(),
        )
        .await
    }

    pub(super) async fn lost_resume(&mut self, fixture: Fixture) -> Result<(), ContractError> {
        let case = Case::LostResume;
        if fixture.request.resume.is_none() {
            return Err(setup(
                case,
                "the fixture opens no conversation to resume".into(),
            ));
        }
        let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
        let ran = self
            .one_turn(case, &fixture, "contract lost resume")
            .await?;
        let first = ran.signals.iter().find_map(|signal| match signal {
            HarnessSignal::Event(event) => Some(event),
            _ => None,
        });
        if !matches!(
            first,
            Some(HarnessEvent::Error {
                continues: true,
                ..
            })
        ) {
            return Err(violation(
                case,
                Invariant::LostResumeNotice,
                format!(
                    "the first event of a session whose conversation was lost is {first:?}, not a continuing error that says so"
                ),
            ));
        }
        self.checked(Invariant::LostResumeNotice);
        if !matches!(ran.continuity, Continuity::Fresh { .. }) {
            return Err(violation(
                case,
                Invariant::ContinuityReported,
                format!(
                    "a session whose conversation was lost reported {:?}",
                    ran.continuity
                ),
            ));
        }
        self.checked(Invariant::ContinuityReported);
        self.check_stream(case, &ran.signals, ran.ended, Some(1))?;
        self.check_gone(
            case,
            Invariant::CloseLeavesNoDescendant,
            ran.process.as_ref(),
            fixture.fake_log.as_deref(),
        )
        .await
    }

    pub(super) async fn config(&mut self, config: ConfigFixture) -> Result<(), ContractError> {
        let case = Case::Config;
        let ConfigFixture { fixture, turns } = config;
        let Some(log) = fixture.fake_log.clone() else {
            return Err(setup(
                case,
                "the case counts process starts in the fake log, and the fixture has none".into(),
            ));
        };
        if turns.is_empty() {
            return Err(setup(
                case,
                "the fixture has no turn that changes anything".into(),
            ));
        }
        let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
        let in_place = self.harness.descriptor().in_place;
        let mut previous = (
            fixture.request.config.clone(),
            fixture.request.instructions.clone(),
        );
        let first = prompt(&fixture, "contract config 0");
        let (session, process, mut stream) = self.open(case, fixture.request).await?.stream();
        self.submit_accepted(case, session.as_ref(), first).await?;
        self.settled_count(case, &mut stream, 1).await?;
        let mut starts = session_starts(&read_log(case, &log)?).len();
        let (mut kept, mut reopened) = (false, false);
        let count = turns.len();
        for (n, (config, instructions)) in turns.into_iter().enumerate() {
            let next = (config, instructions);
            let field = changed_field(&previous, &next)
                .map_err(|detail| setup(case, format!("config turn {}: {detail}", n + 1)))?;
            let input = TurnInput {
                run_id: format!("contract-config-{}", n + 1),
                text: format!("contract config {}", n + 1),
                attachments: Vec::new(),
                config: next.0.clone(),
                instructions: next.1.clone(),
                objectives: None,
            };
            self.submit_accepted(case, session.as_ref(), input).await?;
            self.settled_count(case, &mut stream, n + 2).await?;
            let now = session_starts(&read_log(case, &log)?).len();
            match (field.in_place(&in_place), now > starts) {
                (true, true) => {
                    return Err(violation(
                        case,
                        Invariant::InPlaceKeepsProcess,
                        format!(
                            "a turn that changed only {field:?}, which the descriptor applies in place, started a new process"
                        ),
                    ));
                }
                (false, false) => {
                    return Err(violation(
                        case,
                        Invariant::ReopenNotInPlace,
                        format!(
                            "a turn that changed {field:?}, which the descriptor doesn't apply in place, ran in the running process"
                        ),
                    ));
                }
                (true, false) => kept = true,
                (false, true) => reopened = true,
            }
            starts = now;
            previous = next;
        }
        for (seen, invariant, reason) in [
            (
                kept,
                Invariant::InPlaceKeepsProcess,
                "no turn changed a field the descriptor applies in place",
            ),
            (
                reopened,
                Invariant::ReopenNotInPlace,
                "no turn changed a field the descriptor reopens for",
            ),
        ] {
            if seen {
                self.checked(invariant);
            } else {
                self.skip(case, invariant, reason);
            }
        }
        self.close(case, session.as_ref()).await?;
        drop(session);
        let ended = stream.wait(self.timeout, |seen| seen.ended).await;
        self.check_stream(case, &stream.signals(), ended, Some(count + 1))?;
        self.check_gone(
            case,
            Invariant::CloseLeavesNoDescendant,
            process.as_ref(),
            Some(&log),
        )
        .await
    }

    pub(super) async fn environment(&mut self, mut fixture: Fixture) -> Result<(), ContractError> {
        let case = Case::Environment;
        let Some(log) = fixture.fake_log.clone() else {
            return Err(setup(
                case,
                "the case reads the child's environment from the fake log, and the fixture has none"
                    .into(),
            ));
        };
        let Some(grant) = fixture.request.grant.clone() else {
            return Err(setup(case, "the fixture carries no agent grant".into()));
        };
        let account = self.harness.account_env().map(|codec| {
            let mut applied = fixture.request.env.clone();
            codec.apply(fixture.request.account.as_ref(), &mut applied);
            env_diff(&fixture.request.env, &applied)
        });
        let mut logged: BTreeSet<String> = scrubbed_names().map(String::from).collect();
        logged.extend([CLI_ENDPOINT_ENV, CLI_TOKEN_ENV, "PATH"].map(String::from));
        if let Some((removed, set)) = &account {
            logged.extend(removed.iter().cloned());
            logged.extend(set.keys().cloned());
        }
        if let Some(own) = fixture.request.env.0.get(OsStr::new(LOGGED_ENV_ENV)) {
            let own = own.to_string_lossy();
            logged.extend(own.split(',').map(str::trim).map(String::from));
        }
        logged.retain(|name| !name.is_empty());
        let logged: Vec<String> = logged.into_iter().collect();
        fixture
            .request
            .env
            .0
            .insert(LOGGED_ENV_ENV.into(), OsString::from(logged.join(",")));
        let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
        let ran = self
            .one_turn(case, &fixture, "contract environment")
            .await?;
        self.check_stream(case, &ran.signals, ran.ended, Some(1))?;
        self.check_gone(
            case,
            Invariant::CloseLeavesNoDescendant,
            ran.process.as_ref(),
            Some(&log),
        )
        .await?;
        let records = read_log(case, &log)?;
        let envs = session_starts(&records);
        if envs.is_empty() {
            return Err(setup(case, "the fake log shows no session start".into()));
        }
        for env in envs {
            if let Some(leaked) = env.keys().find(|key| is_scrubbed(OsStr::new(key))) {
                return Err(violation(
                    case,
                    Invariant::EnvScrubbed,
                    format!("the child saw {leaked}"),
                ));
            }
            check_grant(case, env, &grant)?;
            if let Some((removed, set)) = &account {
                if let Some(kept) = removed.iter().find(|key| env.contains_key(*key)) {
                    return Err(violation(
                        case,
                        Invariant::AccountApplied,
                        format!("the child saw {kept}, which the account codec strips"),
                    ));
                }
                if let Some((key, value)) = set
                    .iter()
                    .find(|(key, value)| env.get(*key) != Some(*value))
                {
                    return Err(violation(
                        case,
                        Invariant::AccountApplied,
                        format!(
                            "the codec sets {key}={value}, and the child saw {:?}",
                            env.get(key)
                        ),
                    ));
                }
            }
        }
        self.checked(Invariant::EnvScrubbed);
        self.checked(Invariant::GrantReachesChild);
        match account {
            Some(_) => self.checked(Invariant::AccountApplied),
            None => self.skip(
                case,
                Invariant::AccountApplied,
                "the harness runs as no account",
            ),
        }
        Ok(())
    }
}
