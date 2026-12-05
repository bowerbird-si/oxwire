<?php

return [
    'name' => 'Oxwire Oracle',
    'env' => 'production',
    'debug' => false,
    'timezone' => 'UTC',
    'locale' => 'en',
    'fallback_locale' => 'en',
    'cipher' => 'AES-256-CBC',
    // A public fixture key, deliberately not a deployment secret.
    'key' => 'base64:'.base64_encode(hash('sha256', 'oxwire-conformance-only', true)),
];
