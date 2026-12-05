<?php

return [
    'driver' => 'file',
    'files' => getenv('OXWIRE_ORACLE_SESSION_DIR') ?: storage_path('framework/sessions'),
    'cookie' => 'oxwire_oracle_session',
    'path' => '/',
    'lifetime' => 120,
    'secure' => false,
    'http_only' => true,
    'same_site' => 'lax',
];
