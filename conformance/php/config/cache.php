<?php

return [
    'default' => getenv('OXWIRE_ORACLE_SESSION_DIR') ? 'file' : 'array',
    'stores' => [
        'array' => ['driver' => 'array'],
        'file' => ['driver' => 'file', 'path' => getenv('OXWIRE_ORACLE_SESSION_DIR').'/cache'],
    ],
];
