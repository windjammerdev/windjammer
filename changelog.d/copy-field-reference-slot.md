### Fixed
- **`self.letters.contains(self.ch)` compiles.** A field, literal or sum of a copied type (`char`, `int`, `bool`, ...) given to a list method that takes a reference is borrowed by the receiver's declared type; it was passed by value and refused by rustc.
