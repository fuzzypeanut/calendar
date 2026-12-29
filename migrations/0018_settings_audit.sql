-- Changes to the working hours of the server and of an organization are delivered to the platform's Audit.
ALTER TABLE calendar_event_changes DROP CONSTRAINT calendar_event_changes_resource_kind_check;
ALTER TABLE calendar_event_changes ADD CONSTRAINT calendar_event_changes_resource_kind_check
    CHECK (resource_kind IN ('event', 'calendar', 'calendar.share', 'event.invitation', 'event.mail',
                             'calendar.subscription', 'resource', 'booking', 'settings.server', 'settings.organization'));
