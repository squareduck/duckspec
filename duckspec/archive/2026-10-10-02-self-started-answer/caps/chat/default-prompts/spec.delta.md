# @ Chat default prompts

## @ Requirement: Next-action list

The next-action list for the empty composer SHALL be built as follows. When the session
transcript is empty and a non-empty inherited next-action list is present, the list SHALL
be exactly that inherited list (in order). When the session transcript is empty, no
non-empty inherited list is present, and a first lifecycle option is present, the list
SHALL be exactly that option in empty-send form (a single entry). When the session
transcript is empty and neither a non-empty inherited list nor a first lifecycle option is
present, the list SHALL be empty. When the session transcript is non-empty, the list SHALL
be exactly the trailing next actions extracted from the last non-priming assistant message
(via chat meta-card recognition); if that message has no trailing `next` meta card, the
list SHALL be empty. While an agent turn is open, the list SHALL be empty regardless of
the last assistant message. A non-empty transcript SHALL NOT use an inherited next-action
list. Settled oneshot suggestion strings SHALL NOT be appended, merged, or substituted
into the next-action list. Disk lifecycle options beyond the empty-session bootstrap SHALL
NOT fill the list after the first turn.

For an empty exploration session, the first lifecycle option SHALL be the explore stage
command. For an empty change session, the first lifecycle option SHALL be the first option
of that change's lifecycle ladder from its artifact and step state. Sessions with no
lifecycle ladder (including caps and codex) SHALL have no first lifecycle option from this
bootstrap.

### + Scenario: An open agent turn yields an empty list

- **GIVEN** a session whose last answer has a trailing `next` meta card
- **AND** an agent turn that is open
- **WHEN** the next-action list is built
- **THEN** the list is empty

> test: code
