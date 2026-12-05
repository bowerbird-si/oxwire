<?php

use Illuminate\Foundation\Application;

require_once __DIR__.'/../vendor/autoload.php';

return Application::configure(basePath: dirname(__DIR__))
    ->withRouting(web: __DIR__.'/../routes/web.php')
    ->withProviders([OxwireOracle\OracleServiceProvider::class])
    ->withMiddleware()
    ->withExceptions()
    ->create();
