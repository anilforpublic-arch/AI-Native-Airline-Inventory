-- Notification service tables
-- Creates notifications and notification_templates tables

CREATE TABLE IF NOT EXISTS notification_templates (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    channel TEXT NOT NULL CHECK (channel IN ('email', 'sms', 'push')),
    subject TEXT,  -- Only for email
    body TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS notification_templates_channel_idx ON notification_templates (channel);

CREATE TABLE IF NOT EXISTS notifications (
    id UUID PRIMARY KEY,
    channel TEXT NOT NULL CHECK (channel IN ('email', 'sms', 'push')),
    template_id UUID NOT NULL REFERENCES notification_templates (id),
    "to" TEXT NOT NULL,
    subject TEXT,
    body TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'sent', 'failed')),
    error_message TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    sent_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS notifications_template_id_idx ON notifications (template_id);
CREATE INDEX IF NOT EXISTS notifications_status_idx ON notifications (status);
CREATE INDEX IF NOT EXISTS notifications_channel_idx ON notifications (channel);
CREATE INDEX IF NOT EXISTS notifications_created_at_idx ON notifications (created_at DESC);