# Calendar retained-data maintenance

`purge.sql` uses the existing Registry purge protocol and the shared data-owner
worker. Uninstalling Calendar with its data retained deletes nothing. Install
`purge.sql` once as Calendar's migration role. Grant a separately provisioned
maintenance login access to the database, `USAGE` on `fp_retained` and
`EXECUTE` on `fp_retained.purge(text,text,text,text)`, and no right to a table.
The service's own role must have no access to this schema. A later release
updates only the function; the login keeps its grants.

The data owner registers one live scope for the organization's retained data in
`fp_retained.calendar_scope` and binds a receipt key to it in Registry. After
the uninstall and the confirmed purge plan, the data owner records the plan's
hash in `fp_retained.calendar_purge_grant` and runs the platform's
`components/deploy/data-owner/purge.sh` with the maintenance login. A held
scope is not purged. The worker can be run again when only the receipt was lost.

A purge deletes every row of the organization in all of Calendar's tables, also
the records of changes. Records that were delivered to the platform's Audit stay
there. Before the uninstall, let the running service deliver the rest: no row
of `calendar_event_changes` should have an empty `audit_delivered_at`. The
working hours that apply to the whole server, and the journal of their changes
with the accounts that made them, are not an organization's data and stay.
Backups are not changed.

A migration that adds a table must add it to the lists in `purge.sql` and to
`tests/purge.sh`. The purge refuses to start while a table is missing.
