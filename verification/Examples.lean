/- Closed examples check the guards and ensure useful traces remain possible. -/
import Attachments

namespace Checks
open Attachments

private def k : Key := ⟨17, 42, 1, [11, 38]⟩
private def a : Ticket := ⟨17, 42, 1, 0⟩
private def b : Ticket := ⟨17, 42, 2, 2⟩
private def again := { a with epoch := 2 }
private def upload := run k (initial k) [.chunk a 0 11, .chunk a 1 38, .commit a]
private def sent := step k upload (.send a false)
private def queued := step k upload (.send a true)
private def swap (s : State) (d : Nat) := run k s [.drop, .reconnect d]

theorem firstChunk : Accepts k (initial k) a 0 := by decide
theorem wrongOffset : ¬ Accepts k (initial k) a 1 := by decide
theorem otherAsset : ¬ Accepts k (initial k) {a with asset := 18} 0 := by decide
theorem otherRoom : ¬ Accepts k (initial k) {a with room := 43} 0 := by decide
theorem wrongPeer : ¬ Accepts k (initial k) {a with device := 2} 0 := by decide
theorem foreignResume : ¬ Accepts k (swap (initial k) 2) b 0 := by decide
theorem resumeOwner : Accepts k (swap (step k (initial k) (.chunk a 0 11)) 1) again 1 := by decide
theorem staleEpoch : ¬ Accepts k (swap (initial k) 1) a 0 := by decide
theorem badTail : (run k (initial k) [.chunk a 0 11, .chunk a 1 39, .commit a]).phase =
    .loading := by decide
theorem lateAfterDelete : (run k (initial k) [.chunk a 0 11, .purge, .chunk a 1 38, .commit a,
    .restore]).parts = [] := by decide

theorem draftReadable : upload.phase = .draft ∧ MayRead k upload a := by decide
theorem privateOwner : ¬ MayRead k (swap upload 2) b := by decide
theorem sentShared : MayRead k (swap sent 2) b := by decide
theorem revokeNow : ¬ MayRead k (step k sent .revoke) a := by decide
theorem durablePaths : queued.phase = .queued ∧ sent.phase = .sent := by decide
theorem draftsExcluded : (copy upload).parts = [] ∧ (copy {sent with phase := .loading}).parts = [] := by decide
theorem missingParent : (copy {sent with phase := .gone}).parts = [] := by decide
theorem queuedKept : (copy queued).parts = [(1, 11), (1, 38)] := by decide
theorem restoredTwice : (copy (copy sent)).parts = [(1, 11), (1, 38)] := by decide
theorem noRestoreLogin : ¬ MayRead k (swap (copy sent) 2) {b with epoch := 3} := by decide

end Checks
