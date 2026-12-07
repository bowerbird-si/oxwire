# Declare the stopping behavior of deferred rules

Laravel's validator has the rule list before it visits any field. Its
`shouldStopValidating` checks the current attribute's declared rules by
native name and looks up failures under the unescaped attribute name.
A literal dotted key and a nested path can therefore affect each other's
stop checks. Wildcard parameters are expanded as each rule is visited.

Oxwire knows the native stopping behavior of a ready rule. An opaque
factory, by contrast, cannot tell us whether it yields a native bail or
implicit rule until we call it. Require the caller to declare that
classification separately from both the message name and the factory.
The derive supplies it from the constructor. A factory can still select
different rules across rows if they share the declared stop behavior.

Do not invoke the factory to discover its kind. Even a trial invocation
can evaluate user code or allocate wildcard parameters for a rule the
validator would never reach. The declared classification supplies only
lookahead, while validation of the reached rule still uses the produced
native rule.
