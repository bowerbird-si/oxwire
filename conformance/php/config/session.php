<?php

return [
    'driver' => 'file',
    'files' => getenv('OXWIRE_ORACLE_SESSION_DIR') ?: storage_path('framework/sessions'),
    'cookie' => 'oxwire_oracle_session',
    'path' => '/',
    'lifetime' => 120,
    // The oracle freezes Laravel's clock, so use a non-expiring browser-session cookie.
    'expire_on_close' => true,
    'secure' => false,
    'http_only' => true,
    'same_site' => 'lax',
];
