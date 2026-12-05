-- UID zero is the service-wide default; native display UIDs are nonzero.
CREATE TABLE cds_native_screen_preferences (
    uid bigint PRIMARY KEY,
    selector text,
    hidden boolean
);
