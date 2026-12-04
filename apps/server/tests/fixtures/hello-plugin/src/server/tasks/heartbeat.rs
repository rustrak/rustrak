use rustrak_plugin::prelude::*;

/// Every minute: proves a due task runs, with its own database and its slot.
#[task("* * * * *")]
fn heartbeat(ctx: &Ctx) -> Result<()> {
    let at = ctx.scheduled_at().ok_or(Error::NotFound)?;
    ctx.db().execute(
        "INSERT INTO hits (project_id, path) VALUES (0, ?1)",
        params![format!("heartbeat@{at}")],
    )?;
    Ok(())
}

/// Once a year: proves a task runs only in its own slots.
#[task("0 0 1 1 *")]
fn yearly(ctx: &Ctx) -> Result<()> {
    ctx.db()
        .execute("INSERT INTO hits (project_id, path) VALUES (0, 'yearly')", params![])?;
    Ok(())
}

/// Outlasts the next slot a test asks for: proves a task never overlaps itself.
#[task("* * * * *")]
fn slow(_ctx: &Ctx) -> Result<()> {
    std::thread::sleep(std::time::Duration::from_millis(500));
    Ok(())
}

/// Fails every time: the host logs it and carries on.
#[task("* * * * *")]
fn broken(_ctx: &Ctx) -> Result<()> {
    Err(Error::Internal("broken on purpose".into()))
}

/// When the admin says, in the plugin's settings: proves a schedule can be a
/// setting.
#[task(setting = "digestSchedule")]
fn digest(ctx: &Ctx) -> Result<()> {
    ctx.db()
        .execute("INSERT INTO hits (project_id, path) VALUES (0, 'digest')", params![])?;
    Ok(())
}
