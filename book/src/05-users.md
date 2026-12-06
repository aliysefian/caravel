# Part 5: Users and permissions

A new account starts with **no powers at all**. You grant exactly what it needs.

## Create a read-only colleague

```bash
caravel createuser --username reader
```

(Choose a password, at least 12 characters.) Sign in as `reader` in a private window:
the page says *you do not have access to any models*. Now grant one thing:

```bash
caravel grant --username reader --model articles --actions view
```

```text
Granted 1 new action(s) on 'articles' to 'reader'.
```

Reload the private window — **you do not even need to sign in again**. Articles appear.
There is no *New article* button and no pencil or bin icons.

Check what any account may do:

```bash
caravel permissions --username reader
```

```text
reader:
  articles: view
```

## The four actions

| Action | Allows |
|---|---|
| `view` | see the model, list and open records |
| `add` | create records |
| `change` | edit records |
| `delete` | delete records |

They are independent: `add` does not imply `view`. Grant several at once with
`--actions view,change`, or everything with `--actions all`. Take things away with
`caravel revoke`.

`grant` checks the model name against the models you registered in Part 2, so a typo
(`--model artcles`) is an error, not a silent no-op.

## Hidden buttons are not security

Removing buttons is a courtesy. The server enforces the rules. Try it while signed in as
`reader` — the API refuses:

```text
{"error":{"code":"forbidden","message":"You do not have permission to do that."}}
```

And a model someone cannot view isn't merely forbidden — it answers *not found*, so its
existence isn't revealed.

## Superusers and the audit log

`createsuperuser` accounts can do everything, including reading the **audit log**. As
`admin`, click **Audit log** in the sidebar. Every sign-in, failed sign-in, create, edit
and delete is there, with who did it and — for edits — each field's old and new value.
Your `grant` command appears too, recorded as the actor `cli`.

Passwords and session tokens are never written to the log.

> The audit log is helpful, not tamper-proof: anyone who can write to the database file
> can change it. See [security](https://github.com/aliysefian/caravel/blob/main/docs/security.md).

**Next:** [use the API →](06-api.md)
