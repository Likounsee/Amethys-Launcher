-- Family membership and restrictive parental controls foundation for Amethys 0.4.
-- This migration stores account relationships and policy state only. It does not
-- infer a user's age, collect dates of birth, or itself grant API authorization.
-- Every operation must still be authorized against the authenticated account.

CREATE TABLE account_families (
    id UUID PRIMARY KEY,
    created_by UUID REFERENCES accounts(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX account_families_creator_idx
    ON account_families (created_by, created_at DESC);

CREATE TABLE account_family_members (
    family_id UUID NOT NULL REFERENCES account_families(id) ON DELETE CASCADE,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('guardian', 'child')),
    status TEXT NOT NULL CHECK (status IN ('invited', 'active', 'removed')),
    invited_by UUID NOT NULL,
    invited_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    accepted_at TIMESTAMPTZ,
    removed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (family_id, account_id),
    CHECK (
        (status = 'invited' AND role = 'child'
            AND invited_by IS NOT NULL AND accepted_at IS NULL AND removed_at IS NULL)
        OR
        (status = 'active' AND accepted_at IS NOT NULL AND removed_at IS NULL)
        OR
        (status = 'removed' AND removed_at IS NOT NULL)
    )
);

-- A child can have only one pending or active family at a time. Guardian
-- memberships are not globally unique, allowing multiple family groups.
CREATE UNIQUE INDEX account_family_child_membership_unique_idx
    ON account_family_members (account_id)
    WHERE role = 'child' AND status IN ('invited', 'active');

CREATE INDEX account_family_members_family_role_idx
    ON account_family_members (family_id, role, status, created_at);

CREATE INDEX account_family_members_account_idx
    ON account_family_members (account_id, status, updated_at DESC);

CREATE TABLE account_family_policies (
    family_id UUID NOT NULL,
    child_account_id UUID NOT NULL,
    maximum_age_category SMALLINT NOT NULL DEFAULT 12
        CHECK (maximum_age_category IN (12, 13, 14, 15, 16, 17, 18)),
    allow_profile_discovery BOOLEAN NOT NULL DEFAULT FALSE,
    allow_friend_requests BOOLEAN NOT NULL DEFAULT FALSE,
    allow_chat BOOLEAN NOT NULL DEFAULT FALSE,
    allow_external_connections BOOLEAN NOT NULL DEFAULT FALSE,
    allow_mature_content BOOLEAN NOT NULL DEFAULT FALSE,
    require_purchase_approval BOOLEAN NOT NULL DEFAULT TRUE,
    updated_by UUID REFERENCES accounts(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (family_id, child_account_id),
    FOREIGN KEY (family_id, child_account_id)
        REFERENCES account_family_members (family_id, account_id)
        ON DELETE CASCADE
);

CREATE TABLE account_family_events (
    id UUID PRIMARY KEY,
    family_id UUID NOT NULL REFERENCES account_families(id) ON DELETE CASCADE,
    actor_account_id UUID REFERENCES accounts(id) ON DELETE SET NULL,
    subject_account_id UUID REFERENCES accounts(id) ON DELETE SET NULL,
    event_type TEXT NOT NULL CHECK (event_type IN (
        'family.created',
        'family.child_invited',
        'family.child_joined',
        'family.invitation_declined',
        'family.member_removed',
        'family.policy_updated',
        'family.guardian_left'
    )),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX account_family_events_family_time_idx
    ON account_family_events (family_id, created_at DESC);

-- The runtime may manage family state through parameterized, authorization-
-- checked application services. Event history is append-only for that role.
GRANT SELECT, INSERT, UPDATE, DELETE
    ON account_families, account_family_members, account_family_policies
    TO account_runtime;
GRANT SELECT, INSERT
    ON account_family_events
    TO account_runtime;

-- Migration 0004 grants broad default DML privileges to newly created tables.
-- Explicitly revoke mutation rights here so this table remains append-only.
REVOKE UPDATE, DELETE
    ON account_family_events
    FROM account_runtime;
