-- Cut over the dashboard membership trigger: a local writer that inserts its
-- own organization membership opts out of the bootstrap enrollment.
CREATE OR REPLACE FUNCTION sync_dashboard_membership() RETURNS trigger
LANGUAGE plpgsql
SET search_path FROM CURRENT
AS $$
DECLARE
    bootstrap_id CONSTANT UUID := '00000000-0000-4000-8000-000000000001';
BEGIN
    IF TG_OP = 'INSERT' THEN
        -- The OIDC enrollment transaction writes the exact invited memberships.
        IF NEW.auth_provider = 'oidc'
           AND current_setting('codasaurus.explicit_oidc_membership', true) = 'on' THEN
            RETURN NEW;
        END IF;
        -- Local invite acceptance writes the exact organization membership.
        IF current_setting('codasaurus.explicit_membership', true) = 'on' THEN
            RETURN NEW;
        END IF;
        INSERT INTO organization_memberships
            (organization_id, user_id, role, capabilities, created_at)
        VALUES (bootstrap_id, NEW.id, NEW.role, NEW.capabilities, NEW.created_at);
    ELSIF (OLD.role, OLD.capabilities) IS DISTINCT FROM (NEW.role, NEW.capabilities) THEN
        UPDATE organization_memberships SET role = NEW.role, capabilities = NEW.capabilities
        WHERE organization_id = bootstrap_id AND user_id = NEW.id;
    END IF;
    RETURN NEW;
END;
$$;
