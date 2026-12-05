<?php

namespace OxwireOracle;

final class ModelRow extends \Illuminate\Database\Eloquent\Model
{
    protected $table = 'fixture_rows';
    public $timestamps = false;

    public static function seed(): void
    {
        \Illuminate\Support\Facades\Schema::create('fixture_rows', function ($table) {
            $table->id();
            $table->string('title');
            $table->string('secret');
        });
        static::query()->insert([
            ['id' => 1, 'title' => 'First', 'secret' => 'private draft'],
            ['id' => 2, 'title' => 'Second', 'secret' => 'private draft'],
        ]);
    }
}
