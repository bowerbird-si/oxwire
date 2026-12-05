<?php

namespace OxwireOracle;

final class FixtureEntry extends \Illuminate\Database\Eloquent\Model
{
    public function resolveRouteBinding($value, $field = null)
    {
        return $value === 'welcome' ? $this->forceFill(['message' => 'Hello']) : null;
    }
}
