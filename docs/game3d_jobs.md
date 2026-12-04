# Game3D Jobs

Game3D's job manager is independent of professions. It reads contract
definitions from the repository-level `data/jobs.xml`; each job declares its
own `job_type`, issuer, payment, description and objective list. The board is
opened with **J**.

## Contract XML

Each `<job>` has a unique ID and a profession-owned type. Job IDs and objective
IDs may contain letters, numbers, `_`, `-` and `.`. Payments are non-negative
amounts; `none` means no payout.

```xml
<job id="survey_north_paddock" job_type="survey">
    <title>Survey the North Paddock</title>
    <issuer>Mara Jensen</issuer>
    <description>Record the ground conditions.</description>
    <payment>300</payment>
    <objectives>
        <objective id="north_samples" type="survey_area"
                   description="Survey the north paddock boundary">
            <config area_id="north_paddock" samples_required="4"/>
        </objective>
    </objectives>
</job>
```

`job_type` and objective `type` are open identifiers, not enums. The manager
stores objective configuration as strings and does not interpret it. A bad job
is warned about and skipped without preventing other valid jobs from loading.
The loader also accepts the existing legacy names such as `job_id`,
`job_title`, `job_issued_by`, `job_description` and `job_payment`.

## Profession integration

Each profession registers one `JobObjectiveHandler` for its job type through
the public `JobSystem` resource. The handler receives an objective definition,
its current JSON progress and a player-scoped `JobEvent`; it returns either no
change or new progress plus a completion flag. The central manager applies
those updates, completes a contract only when every objective is complete,
and credits the contract owner's wallet. A failed payout is retained and can
be retried from the board.

For example, a future survey plugin can register `survey` and react to events
such as `survey.sample_collected`; delivery, construction and farming can
register separate handlers without changing this manager. Events include an
`actor_id` so one player's action cannot progress another player's contract.
Handler errors and panics are warned and isolated to the affected objective.

No profession handlers are connected yet. The included definitions demonstrate
the data format and board; their objectives cannot currently be completed.

## Persistence

Accepted contracts are stored by the Game3D save-provider registry, including
their owner, a snapshot of the accepted terms, each objective's progress,
completion state and payout state. XML edits therefore affect new acceptances,
not contracts already in a save. Profession handlers are runtime registrations
and are supplied again by their plugins on each launch.
