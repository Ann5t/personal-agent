// PDF.js also runs in its own worker, where the main page's built-ins
// are unavailable. Keep these additions out of the initial chat bundle.
import 'core-js/modules/es.array.at.js'
import 'core-js/modules/es.array-buffer.transfer-to-fixed-length.js'
import 'core-js/modules/es.object.has-own.js'
import 'core-js/modules/es.promise.with-resolvers.js'
import 'core-js/modules/es.string.at-alternative.js'
import 'core-js/modules/es.string.replace-all.js'
import 'core-js/modules/es.typed-array.at.js'
